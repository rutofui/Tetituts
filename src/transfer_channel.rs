//! Framed data for one accepted offer. The caller binds each fresh connection
//! to that offer and negotiates the receiver's current position on control.
//! `authorize` checks live permission and cancellation. An in-flight operation
//! may finish. Use the connection's ShutdownHandle to interrupt blocked network
//! I/O. Recheck local authorization before publishing and never publish on cancellation.
//!
//! Frames: CHUNK `[1][u32 index][u64 offset][data]`, END `[2]`, ACK `[3]`.
//! With TRANSFER_CHECKPOINTS the reverse direction also carries `[4][u32 index]`
//! after each group of 64 non-empty files. All integers are big-endian.
//!
//! # Resume
//! `resume` is `Receiver::position()` of the receiver as is. `None` means the
//! receiver already verified every byte (including transfers that only hold
//! directories or empty files): the sender goes straight to END and waits for
//! ACK. `Some(pos)` is valid only for a file of size > 0 with offset < size
//! (`Receiver::position()` skips directories and empty files). The wire form
//! (`TransferAnswer.resume`, K-2) is `Option<(u32, u64)>`; convert with
//! [`resume_to_wire`] and [`resume_from_wire`], and check it against the manifest
//! with [`validate_resume`] (also done by `send_with` and `relay`).
//!
//! # Lazy sending
//! [`send_with`] opens each source exactly when its turn comes, checks metadata,
//! sends it and drops the handle before opening the next one: at most one source
//! handle at a time. Empty files and directories are never opened.
//!
//! # Relay
//! [`relay`] forwards validated frames from sender to receiver without touching
//! disk. A failure on either leg closes both connections; relays cannot be resumed.

use crate::proto::Caps;
use crate::transfer_manifest::{EntryKind, ManifestEntry, ValidatedManifest};
use crate::transfer_storage::{ReceivePosition, Receiver, MAX_CHUNK_BYTES};
use crate::transport::{Channel, Connection, MAX_FRAME_BYTES};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

const HEADER: usize = 1 + 4 + 8;
pub const PAYLOAD_LIMIT: usize = if MAX_CHUNK_BYTES < MAX_FRAME_BYTES - HEADER {
    MAX_CHUNK_BYTES
} else {
    MAX_FRAME_BYTES - HEADER
};
const CHUNK: u8 = 1;
const END: u8 = 2;
const ACK: u8 = 3;
const CHECKPOINT: u8 = 4;
const FILES_PER_CHECKPOINT: usize = 64;

/// Negotiation and counters belong to this attempt and this leg only. The
/// receiver may spend longer syncing many small files than a single I/O
/// deadline. Bound the backlog without extending deadlines on a stalled link.
pub(crate) struct TransferLink {
    connection: Connection,
    checkpoints: bool,
    in_batch: usize,
}

enum Direction {
    Sent,
    Received,
}

impl TransferLink {
    pub(crate) fn new(connection: Connection, negotiated: Caps) -> Self {
        Self {
            connection,
            checkpoints: negotiated.contains(Caps::TRANSFER_CHECKPOINTS),
            in_batch: 0,
        }
    }

    /// Count only the last chunk of a file, including a resumed suffix.
    /// A checkpoint is flow control. Only the terminal ACK confirms verification.
    fn file_finished(
        &mut self,
        index: usize,
        direction: Direction,
        authorize: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        if !self.checkpoints {
            return Ok(());
        }
        self.in_batch += 1;
        if self.in_batch < FILES_PER_CHECKPOINT {
            return Ok(());
        }
        let index = u32::try_from(index).map_err(|_| invalid("invalid checkpoint index"))?;
        let mut frame = [CHECKPOINT; 5];
        frame[1..].copy_from_slice(&index.to_be_bytes());
        authorize()?;
        match direction {
            Direction::Sent => {
                let reply = self.connection.read_frame()?;
                authorize()?;
                if reply.as_slice() != frame {
                    return Err(invalid("expected matching transfer checkpoint"));
                }
            }
            Direction::Received => {
                self.connection.write_frame(&frame)?;
                authorize()?;
            }
        }
        self.in_batch = 0;
        Ok(())
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn require_data(connection: &Connection) -> io::Result<()> {
    if connection.channel() == Channel::Data {
        Ok(())
    } else {
        Err(invalid("file transfer requires a data connection"))
    }
}

enum Frame<'a> {
    Chunk(ReceivePosition, &'a [u8]),
    End,
    Ack,
}

fn decode(bytes: &[u8]) -> io::Result<Frame<'_>> {
    match bytes {
        [END] => Ok(Frame::End),
        [ACK] => Ok(Frame::Ack),
        [CHUNK, ..] if (HEADER + 1..=HEADER + PAYLOAD_LIMIT).contains(&bytes.len()) => {
            let file_index = u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize;
            let offset = u64::from_be_bytes(bytes[5..HEADER].try_into().unwrap());
            Ok(Frame::Chunk(
                ReceivePosition { file_index, offset },
                &bytes[HEADER..],
            ))
        }
        _ => Err(invalid("malformed transfer frame")),
    }
}

fn accept_frame(receiver: &mut Receiver, frame: Frame<'_>, _allow_batch: bool) -> io::Result<bool> {
    match frame {
        Frame::Chunk(position, data) => {
            #[cfg(target_os = "linux")]
            receiver.write_range(position, data, _allow_batch)?;
            #[cfg(not(target_os = "linux"))]
            receiver.write_chunk(position, data)?;
            Ok(false)
        }
        Frame::End if receiver.is_complete() => Ok(true),
        Frame::End => Err(invalid("transfer ended before verification")),
        Frame::Ack => Err(invalid("unexpected acknowledgement")),
    }
}

/// Return after acknowledging verified staged content. Transport failures leave
/// the receiver available to resume. Publishing remains a local decision.
pub fn receive(
    connection: Connection,
    receiver: &mut Receiver,
    authorize: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    receive_with_progress(
        TransferLink::new(connection, Caps::empty()),
        receiver,
        authorize,
        |_| {},
    )
}

pub(crate) fn receive_with_progress(
    mut link: TransferLink,
    receiver: &mut Receiver,
    mut authorize: impl FnMut() -> io::Result<()>,
    mut progress: impl FnMut(u64),
) -> io::Result<()> {
    require_data(&link.connection)?;
    let mut unreported = 0;
    let result = (|| loop {
        authorize()?;
        let bytes = link.connection.read_frame()?;
        authorize()?;
        let before = receiver.position();
        // The sender waits at each checkpoint. Finish every outstanding
        // sync before the checkpoint, the final ACK or any resume.
        // Legacy senders wait only for the final ACK and still benefit
        // from local batching. No extra frames are sent on those links.
        let allow_batch = !link.checkpoints || link.in_batch + 1 < FILES_PER_CHECKPOINT;
        if accept_frame(receiver, decode(&bytes)?, allow_batch)? {
            authorize()?;
            link.connection.write_frame(&[ACK])?;
            return authorize();
        }
        unreported += (bytes.len() - HEADER) as u64;
        #[cfg(target_os = "linux")]
        let ready = !receiver.sync_pending();
        #[cfg(not(target_os = "linux"))]
        let ready = true;
        if ready {
            progress(std::mem::take(&mut unreported));
        }
        if let Some(at) = before {
            if receiver
                .position()
                .is_none_or(|next| next.file_index != at.file_index)
            {
                link.file_finished(at.file_index, Direction::Received, &mut authorize)?;
            }
        }
    })();
    #[cfg(target_os = "linux")]
    receiver.flush_verified()?;
    result
}

/// Wire form of a resume position (`TransferAnswer.resume`). An index beyond
/// `u32` cannot occur for a valid manifest and saturates (rejected on validation).
pub fn resume_to_wire(resume: Option<ReceivePosition>) -> Option<(u32, u64)> {
    resume.map(|position| {
        (
            u32::try_from(position.file_index).unwrap_or(u32::MAX),
            position.offset,
        )
    })
}

/// Inverse of [`resume_to_wire`]. Does not validate; see [`validate_resume`].
pub fn resume_from_wire(wire: Option<(u32, u64)>) -> Option<ReceivePosition> {
    wire.map(|(index, offset)| ReceivePosition {
        file_index: index as usize,
        offset,
    })
}

/// A resume position must point inside a file of size > 0 (offset < size).
/// `None` is always valid (everything already verified).
pub fn validate_resume(
    manifest: &ValidatedManifest,
    resume: Option<ReceivePosition>,
) -> io::Result<()> {
    let Some(position) = resume else {
        return Ok(());
    };
    let entry = manifest
        .entries()
        .get(position.file_index)
        .ok_or_else(|| invalid("unknown resume index"))?;
    if entry.kind != EntryKind::File || entry.size == 0 || position.offset >= entry.size {
        return Err(invalid("invalid resume offset"));
    }
    Ok(())
}

fn sends_data(entry: &ManifestEntry) -> bool {
    entry.kind == EntryKind::File && entry.size > 0
}

/// Send one file from `offset`; the handle lives only inside this call.
#[allow(clippy::too_many_arguments)]
fn send_file(
    connection: &mut Connection,
    frame: &mut [u8],
    index: usize,
    entry: &ManifestEntry,
    mut offset: u64,
    open: &mut impl FnMut(usize, &ManifestEntry) -> io::Result<File>,
    authorize: &mut impl FnMut() -> io::Result<()>,
    pace: &mut impl FnMut(usize) -> io::Result<()>,
) -> io::Result<()> {
    authorize()?;
    let mut file = open(index, entry)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != entry.size {
        return Err(invalid("source differs from offered file"));
    }
    file.seek(SeekFrom::Start(offset))?;
    frame[1..5].copy_from_slice(&(index as u32).to_be_bytes());
    while offset < entry.size {
        let length = (entry.size - offset).min(PAYLOAD_LIMIT as u64) as usize;
        frame[5..HEADER].copy_from_slice(&offset.to_be_bytes());
        authorize()?;
        pace(length)?;
        file.read_exact(&mut frame[HEADER..HEADER + length])
            .map_err(|e| {
                if e.kind() == io::ErrorKind::UnexpectedEof {
                    invalid("source differs from offered file")
                } else {
                    e
                }
            })?;
        authorize()?;
        connection.write_frame(&frame[..HEADER + length])?;
        offset += length as u64;
    }
    Ok(())
}

/// Lazy sender. `open(index, entry)` is called exactly when entry `index`
/// (a non-empty file) is due; the returned handle is checked (`is_file`, size
/// equals the manifest), sent from the right offset and dropped before the next
/// open. Errors from `open` pass through unchanged (so callers can downcast
/// a "source changed" error). `pace(n)` runs before each CHUNK of `n` bytes
/// (token bucket, D-21; may sleep). `resume`: see the module head.
/// Success requires the receiver's terminal verification acknowledgement.
pub fn send_with(
    connection: Connection,
    manifest: &ValidatedManifest,
    open: impl FnMut(usize, &ManifestEntry) -> io::Result<File>,
    resume: Option<ReceivePosition>,
    authorize: impl FnMut() -> io::Result<()>,
    pace: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<()> {
    send_on(
        TransferLink::new(connection, Caps::empty()),
        manifest,
        open,
        resume,
        authorize,
        pace,
    )
}

pub(crate) fn send_on(
    mut link: TransferLink,
    manifest: &ValidatedManifest,
    mut open: impl FnMut(usize, &ManifestEntry) -> io::Result<File>,
    resume: Option<ReceivePosition>,
    mut authorize: impl FnMut() -> io::Result<()>,
    mut pace: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<()> {
    require_data(&link.connection)?;
    validate_resume(manifest, resume)?;
    let entries = manifest.entries();
    if let Some(position) = resume {
        let mut frame = vec![0; HEADER + PAYLOAD_LIMIT];
        frame[0] = CHUNK;
        for (index, entry) in entries.iter().enumerate().skip(position.file_index) {
            if !sends_data(entry) {
                continue;
            }
            let offset = if index == position.file_index {
                position.offset
            } else {
                0
            };
            send_file(
                &mut link.connection,
                &mut frame,
                index,
                entry,
                offset,
                &mut open,
                &mut authorize,
                &mut pace,
            )?;
            link.file_finished(index, Direction::Sent, &mut authorize)?;
        }
    }
    authorize()?;
    link.connection.write_frame(&[END])?;
    authorize()?;
    let reply = link.connection.read_frame()?;
    authorize()?;
    match decode(&reply)? {
        Frame::Ack => Ok(()),
        _ => Err(invalid("expected verification acknowledgement")),
    }
}

/// Compatible sender over ready handles indexed by manifest entry (directories
/// need none). Same semantics as [`send_with`] with a no-op pace; handles are
/// cloned with `try_clone` when their turn comes.
pub fn send(
    connection: Connection,
    manifest: &ValidatedManifest,
    files: &mut [Option<File>],
    resume: Option<ReceivePosition>,
    authorize: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    if files.len() != manifest.entries().len() {
        return Err(invalid("source handle list differs from manifest"));
    }
    send_with(
        connection,
        manifest,
        |index, _| {
            files[index]
                .as_ref()
                .ok_or_else(|| invalid("missing source handle"))?
                .try_clone()
        },
        resume,
        authorize,
        |_| Ok(()),
    )
}

/// The next position after consuming `length` bytes at `at`; `None` once every
/// byte of the manifest has been passed.
fn advance(entries: &[ManifestEntry], at: ReceivePosition, length: u64) -> Option<ReceivePosition> {
    let offset = at.offset + length;
    if offset < entries[at.file_index].size {
        return Some(ReceivePosition {
            file_index: at.file_index,
            offset,
        });
    }
    (at.file_index + 1..entries.len())
        .find(|&index| sends_data(&entries[index]))
        .map(|file_index| ReceivePosition {
            file_index,
            offset: 0,
        })
}

fn relay_frames(
    incoming: &mut TransferLink,
    outgoing: &mut TransferLink,
    manifest: &ValidatedManifest,
    resume: Option<ReceivePosition>,
    authorize: &mut impl FnMut() -> io::Result<()>,
    pace: &mut impl FnMut(usize) -> io::Result<()>,
) -> io::Result<u64> {
    let entries = manifest.entries();
    let mut expected = resume;
    let mut forwarded = 0u64;
    loop {
        authorize()?;
        let bytes = incoming.connection.read_frame()?;
        authorize()?;
        match decode(&bytes)? {
            Frame::Chunk(position, data) => {
                let at = expected.ok_or_else(|| invalid("chunk after the last byte"))?;
                let remaining = entries[at.file_index].size - at.offset;
                if position != at || data.len() as u64 > remaining {
                    return Err(invalid("chunk out of manifest order"));
                }
                pace(data.len())?;
                outgoing.connection.write_frame(&bytes)?;
                if data.len() as u64 == remaining {
                    // Wait for downstream progress before releasing the next
                    // group upstream. Either leg can be a legacy connection.
                    outgoing.file_finished(at.file_index, Direction::Sent, authorize)?;
                    incoming.file_finished(at.file_index, Direction::Received, authorize)?;
                }
                forwarded += data.len() as u64;
                expected = advance(entries, at, data.len() as u64);
            }
            Frame::End if expected.is_none() => {
                outgoing.connection.write_frame(&[END])?;
                break;
            }
            Frame::End => return Err(invalid("transfer ended before all bytes")),
            Frame::Ack => return Err(invalid("unexpected acknowledgement")),
        }
    }
    authorize()?;
    let reply = outgoing.connection.read_frame()?;
    authorize()?;
    match decode(&reply)? {
        Frame::Ack => {}
        _ => return Err(invalid("expected verification acknowledgement")),
    }
    incoming.connection.write_frame(&[ACK])?;
    Ok(forwarded)
}

/// Hub relay B -> C without writing to disk or hashing. `incoming` is the
/// sender's data connection, `outgoing` the receiver's; both must be
/// `Channel::Data`. `resume` is C's starting position, passed to B as is (the
/// caller conveys it on control); B's frames must follow the manifest exactly
/// from there (format, index/offset order, length within the file) or the relay
/// fails with `InvalidData`. END is forwarded only after every byte was; then
/// C's ACK is forwarded to B. Returns the number of payload bytes forwarded.
/// Any error closes BOTH connections (shutdown handles) so the other side fails
/// fast instead of hanging; a relay has no state to resume.
pub fn relay(
    incoming: Connection,
    outgoing: Connection,
    manifest: &ValidatedManifest,
    resume: Option<ReceivePosition>,
    authorize: impl FnMut() -> io::Result<()>,
) -> io::Result<u64> {
    relay_with(incoming, outgoing, manifest, resume, authorize, |_| Ok(()))
}

/// [`relay`] with a rate hook. `pace(n)` runs once for each validated CHUNK
/// carrying `n` payload bytes, immediately BEFORE that chunk is written to
/// `outgoing`; END and ACK never call it. An error from `pace` fails the relay
/// like any other error: both connections are shut down and the chunk is not
/// forwarded. For the D-21 token bucket, `pace` follows the lease of the `to`
/// leg (`JobFlags.throttle` of `Effect::StartRelay`). It may sleep (block) on
/// the worker thread; pair it with I/O timeouts on both legs so a long sleep
/// does not leave the peers hanging unnoticed.
pub fn relay_with(
    incoming: Connection,
    outgoing: Connection,
    manifest: &ValidatedManifest,
    resume: Option<ReceivePosition>,
    authorize: impl FnMut() -> io::Result<()>,
    pace: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<u64> {
    relay_on(
        TransferLink::new(incoming, Caps::empty()),
        TransferLink::new(outgoing, Caps::empty()),
        manifest,
        resume,
        authorize,
        pace,
    )
}

pub(crate) fn relay_on(
    mut incoming: TransferLink,
    mut outgoing: TransferLink,
    manifest: &ValidatedManifest,
    resume: Option<ReceivePosition>,
    mut authorize: impl FnMut() -> io::Result<()>,
    mut pace: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<u64> {
    require_data(&incoming.connection)?;
    require_data(&outgoing.connection)?;
    validate_resume(manifest, resume)?;
    let handles = [
        incoming.connection.shutdown_handle()?,
        outgoing.connection.shutdown_handle()?,
    ];
    let result = relay_frames(
        &mut incoming,
        &mut outgoing,
        manifest,
        resume,
        &mut authorize,
        &mut pace,
    );
    if result.is_err() {
        for handle in &handles {
            let _ = handle.shutdown();
        }
    }
    result
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::transfer_manifest::{validate, ManifestEntry};
    use sha2::{Digest, Sha256};

    #[test]
    fn accepts_only_complete_verified_ranges_before_end() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        let manifest = validate(vec![ManifestEntry {
            path: "sample".into(),
            kind: EntryKind::File,
            size: 2,
        }])
        .unwrap();
        let hash: [u8; 32] = Sha256::digest(b"ab").into();
        let mut receiver = Receiver::begin(&path, manifest, vec![hash], 2).unwrap();
        let mut chunk = vec![0; HEADER];
        chunk[0] = CHUNK;
        assert!(decode(&chunk).is_err());
        chunk.push(b'a');
        assert!(!accept_frame(&mut receiver, decode(&chunk).unwrap(), false).unwrap());
        assert!(accept_frame(&mut receiver, decode(&chunk).unwrap(), false).is_err());
        assert!(accept_frame(&mut receiver, decode(&[END]).unwrap(), false).is_err());
        chunk[HEADER - 1] = 1;
        chunk[HEADER] = b'b';
        chunk.push(b'c');
        assert!(accept_frame(&mut receiver, decode(&chunk).unwrap(), false).is_err());
        chunk.pop();
        assert!(!accept_frame(&mut receiver, decode(&chunk).unwrap(), false).unwrap());
        assert!(accept_frame(&mut receiver, decode(&[END]).unwrap(), false).unwrap());
        assert!(decode(&[END, 0]).is_err());
        assert!(decode(&vec![CHUNK; MAX_FRAME_BYTES + 1]).is_err());
    }

    #[test]
    fn resumes_after_authorization_is_withdrawn_on_bound_tls() {
        use crate::transport::Credentials;
        use rcgen::{generate_simple_self_signed, CertifiedKey, KeyPair};
        use rustls::pki_types::{PrivatePkcs8KeyDer, ServerName};
        use std::{
            io::Write,
            net::{TcpListener, TcpStream},
            sync::Arc,
            thread,
            time::Duration,
        };

        const NAME: &str = "tetituts.local";
        const TIMEOUT: Duration = Duration::from_secs(5);
        let cert = || generate_simple_self_signed(vec![NAME.into()]).unwrap();
        let credentials = |own: &CertifiedKey<KeyPair>, peer: &CertifiedKey<KeyPair>| Credentials {
            certificate: own.cert.der().clone(),
            key: PrivatePkcs8KeyDer::from(own.signing_key.serialize_der()).into(),
            peer: peer.cert.der().clone(),
        };
        let (a, b) = (cert(), cert());
        let (client, server) = (credentials(&a, &b), credentials(&b, &a));
        let bytes = vec![23u8; PAYLOAD_LIMIT + 1];
        let size = bytes.len() as u64;
        let hash: [u8; 32] = Sha256::digest(&bytes).into();
        let manifest = validate(vec![ManifestEntry {
            path: "sample".into(),
            kind: EntryKind::File,
            size,
        }])
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut receiver = Receiver::begin(&root, manifest.clone(), vec![hash], size).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_thread = thread::spawn(move || {
            let accept = || {
                server
                    .accept(listener.accept().unwrap().0, TIMEOUT)
                    .unwrap()
            };
            let control = accept();
            let owner = Arc::new(());
            let binding = control.control_binding(Arc::downgrade(&owner), 1).unwrap();
            for attempt in 0..2 {
                let mut data = accept();
                let offer = data.read_data_offer().unwrap();
                assert_eq!(offer, [attempt; 16]);
                data.bind_data_with(&binding, offer).unwrap();
                let mut checks = 0;
                let result = receive(data, &mut receiver, || {
                    checks += 1;
                    // Deny after reading the second chunk, before staging it.
                    if attempt == 0 && checks == 4 {
                        Err(io::ErrorKind::PermissionDenied.into())
                    } else {
                        Ok(())
                    }
                });
                if attempt == 0 {
                    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
                    assert_eq!(receiver.position().unwrap().offset, PAYLOAD_LIMIT as u64);
                } else {
                    result.unwrap();
                    receiver.publish("received").unwrap();
                }
            }
        });
        let connect = |channel| {
            client
                .connect(
                    TcpStream::connect_timeout(&address, TIMEOUT).unwrap(),
                    ServerName::try_from(NAME).unwrap(),
                    channel,
                    TIMEOUT,
                )
                .unwrap()
        };
        let control = connect(Channel::Control);
        let owner = Arc::new(());
        let binding = control.control_binding(Arc::downgrade(&owner), 1).unwrap();
        let mut source = tempfile::tempfile().unwrap();
        source.write_all(&bytes).unwrap();
        let mut handles = [Some(source)];
        for attempt in 0..2 {
            let mut data = connect(Channel::Data);
            data.send_data_offer([attempt; 16]).unwrap();
            data.bind_data_with(&binding, [attempt; 16]).unwrap();
            let offset = if attempt == 0 {
                0
            } else {
                PAYLOAD_LIMIT as u64
            };
            let result = send(
                data,
                &manifest,
                &mut handles,
                Some(ReceivePosition {
                    file_index: 0,
                    offset,
                }),
                || Ok(()),
            );
            if attempt == 0 {
                assert!(result.is_err());
                assert!(!root.join("received").exists());
            } else {
                result.unwrap();
            }
        }
        server_thread.join().unwrap();
        assert_eq!(std::fs::read(root.join("received/sample")).unwrap(), bytes);
    }

    // ---- Pembantu jaringan: koneksi data TLS loopback terikat ----

    use crate::identity::SERVER_NAME;
    use crate::link::ControlBinding;
    use crate::testkit::net::credential_pair;
    use crate::transport::Credentials;
    use std::net::{TcpListener, TcpStream};
    use std::os::fd::{AsRawFd, BorrowedFd};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::thread;
    use std::time::Duration;

    const T: Duration = Duration::from_secs(5);
    const PL: usize = PAYLOAD_LIMIT;

    static SERIAL: Mutex<()> = Mutex::new(());

    /// Tes jaringan berjalan satu per satu (tes RLIMIT mengubah seluruh proses).
    fn serial() -> MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    struct Link {
        client: Credentials,
        server: Credentials,
        listener: TcpListener,
        /// Koneksi kendali tetap terbuka; token umur sesi dipegang `_owners`.
        _ctl: (Connection, Connection),
        _owners: (Arc<()>, Arc<()>),
        bind_client: ControlBinding,
        bind_server: ControlBinding,
    }

    fn connect(creds: &Credentials, listener: &TcpListener, channel: Channel) -> Connection {
        let address = listener.local_addr().unwrap();
        creds
            .connect(
                TcpStream::connect_timeout(&address, T).unwrap(),
                rustls::pki_types::ServerName::try_from(SERVER_NAME).unwrap(),
                channel,
                T,
            )
            .unwrap()
    }

    impl Link {
        fn new() -> Self {
            let pair = credential_pair().unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let (ctl_client, ctl_server) = thread::scope(|scope| {
                let acceptor =
                    scope.spawn(|| pair.server.accept(listener.accept().unwrap().0, T).unwrap());
                let client = connect(&pair.client, &listener, Channel::Control);
                (client, acceptor.join().unwrap())
            });
            let owners = (Arc::new(()), Arc::new(()));
            let bind_client = ctl_client
                .control_binding(Arc::downgrade(&owners.0), 1)
                .unwrap();
            let bind_server = ctl_server
                .control_binding(Arc::downgrade(&owners.1), 1)
                .unwrap();
            Self {
                client: pair.client,
                server: pair.server,
                listener,
                _ctl: (ctl_client, ctl_server),
                _owners: owners,
                bind_client,
                bind_server,
            }
        }

        /// Koneksi data baru terikat: (sisi klien/pengirim, sisi server/penerima).
        fn data(&self, offer: u8) -> (Connection, Connection) {
            thread::scope(|scope| {
                let acceptor = scope.spawn(|| {
                    let mut data = self
                        .server
                        .accept(self.listener.accept().unwrap().0, T)
                        .unwrap();
                    let opener = data.read_data_offer().unwrap();
                    assert_eq!(opener, [offer; 16]);
                    data.bind_data_with(&self.bind_server, opener).unwrap();
                    data.set_io_timeout(T).unwrap();
                    data
                });
                let mut client = connect(&self.client, &self.listener, Channel::Data);
                client.send_data_offer([offer; 16]).unwrap();
                client
                    .bind_data_with(&self.bind_client, [offer; 16])
                    .unwrap();
                client.set_io_timeout(T).unwrap();
                (client, acceptor.join().unwrap())
            })
        }
    }

    fn pattern(length: usize, seed: usize) -> Vec<u8> {
        (0..length).map(|i| ((i * 31 + seed) % 251) as u8).collect()
    }

    /// Pohon sumber di disk; `None` = direktori.
    struct Tree {
        dir: tempfile::TempDir,
        entries: Vec<ManifestEntry>,
        contents: Vec<Option<Vec<u8>>>,
    }

    impl Tree {
        fn new(spec: Vec<(String, Option<Vec<u8>>)>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let mut entries = Vec::new();
            let mut contents = Vec::new();
            for (path, data) in spec {
                let full = dir.path().join(&path);
                let size = match &data {
                    Some(bytes) => {
                        std::fs::write(&full, bytes).unwrap();
                        bytes.len() as u64
                    }
                    None => {
                        std::fs::create_dir(&full).unwrap();
                        0
                    }
                };
                entries.push(ManifestEntry {
                    path,
                    kind: if data.is_some() {
                        EntryKind::File
                    } else {
                        EntryKind::Directory
                    },
                    size,
                });
                contents.push(data);
            }
            Self {
                dir,
                entries,
                contents,
            }
        }

        fn manifest(&self) -> ValidatedManifest {
            validate(self.entries.clone()).unwrap()
        }

        fn hashes(&self) -> Vec<[u8; 32]> {
            self.contents
                .iter()
                .flatten()
                .map(|bytes| Sha256::digest(bytes).into())
                .collect()
        }

        fn receiver(&self, destination: &Path) -> Receiver {
            let total = self.manifest().total_file_bytes();
            Receiver::begin(destination, self.manifest(), self.hashes(), total).unwrap()
        }

        fn assert_published(&self, root: &Path, name: &str) {
            for (entry, data) in self.entries.iter().zip(&self.contents) {
                let path = root.join(name).join(&entry.path);
                match data {
                    Some(bytes) => assert_eq!(&std::fs::read(&path).unwrap(), bytes),
                    None => assert!(path.is_dir()),
                }
            }
        }
    }

    #[allow(clippy::unnecessary_cast)] // tipe st_dev berbeda per OS
    fn still_open(fd: i32, dev: u64, ino: u64) -> bool {
        // SAFETY: hanya untuk fstat; fd boleh sudah tertutup (EBADF).
        let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
        rustix::fs::fstat(borrowed)
            .map(|stat| stat.st_dev as u64 == dev && stat.st_ino as u64 == ino)
            .unwrap_or(false)
    }

    /// Pembuka penghitung: mencatat indeks yang dibuka dan berapa kali handle
    /// sebelumnya masih terbuka saat berkas berikutnya dibuka.
    #[derive(Clone, Default)]
    struct OpenLog {
        opened: Arc<Mutex<Vec<usize>>>,
        overlaps: Arc<AtomicUsize>,
    }

    #[allow(clippy::unnecessary_cast)]
    impl OpenLog {
        fn opener(&self, root: PathBuf) -> impl FnMut(usize, &ManifestEntry) -> io::Result<File> {
            let log = self.clone();
            let mut last: Option<(i32, u64, u64)> = None;
            move |index, entry| {
                if let Some((fd, dev, ino)) = last.take() {
                    if still_open(fd, dev, ino) {
                        log.overlaps.fetch_add(1, Ordering::SeqCst);
                    }
                }
                let file = File::open(root.join(&entry.path))?;
                let stat = rustix::fs::fstat(&file)?;
                last = Some((file.as_raw_fd(), stat.st_dev as u64, stat.st_ino as u64));
                log.opened.lock().unwrap().push(index);
                Ok(file)
            }
        }

        fn opened(&self) -> Vec<usize> {
            self.opened.lock().unwrap().clone()
        }

        fn overlaps(&self) -> usize {
            self.overlaps.load(Ordering::SeqCst)
        }
    }

    /// Penerima di thread lain, pengirim di thread ini.
    fn run(
        link: &Link,
        offer: u8,
        receiver: &mut Receiver,
        send: impl FnOnce(Connection) -> io::Result<()>,
    ) -> (io::Result<()>, io::Result<()>) {
        let (client, server) = link.data(offer);
        thread::scope(|scope| {
            let receiving = scope.spawn(|| receive(server, receiver, || Ok(())));
            let sent = send(client);
            (sent, receiving.join().unwrap())
        })
    }

    fn abort_after(chunks: usize) -> impl FnMut(usize) -> io::Result<()> {
        let mut seen = 0;
        move |_| {
            seen += 1;
            if seen > chunks {
                Err(io::ErrorKind::ConnectionAborted.into())
            } else {
                Ok(())
            }
        }
    }

    fn no_stage_left(root: &Path) {
        let leftovers: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tetituts-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    fn mixed_tree() -> Tree {
        Tree::new(vec![
            ("d".into(), None),
            ("a".into(), Some(pattern(100, 1))),
            ("empty".into(), Some(Vec::new())),
            ("d/b".into(), Some(pattern(2 * PL + 5, 2))),
            ("c".into(), Some(pattern(PL, 3))),
        ])
    }

    #[test]
    fn lazy_send_opens_each_file_once_and_one_at_a_time() {
        let _serial = serial();
        let link = Link::new();
        let tree = mixed_tree();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        let log = OpenLog::default();
        let manifest = tree.manifest();
        let opener = log.opener(tree.dir.path().to_path_buf());
        let (sent, received) = run(&link, 1, &mut receiver, |data| {
            send_with(
                data,
                &manifest,
                opener,
                receiver_position(&manifest),
                || Ok(()),
                |_| Ok(()),
            )
        });
        sent.unwrap();
        received.unwrap();
        // Indeks 1 (a), 3 (d/b), 4 (c); tanpa direktori 0 dan berkas kosong 2.
        assert_eq!(log.opened(), vec![1, 3, 4]);
        assert_eq!(log.overlaps(), 0);
        assert!(receiver.is_complete());
        receiver.publish("out").unwrap();
        tree.assert_published(&root, "out");
    }

    /// Posisi awal penerima baru: file pertama berukuran > 0 (mengikuti `Receiver::position`).
    fn receiver_position(manifest: &ValidatedManifest) -> Option<ReceivePosition> {
        manifest
            .entries()
            .iter()
            .position(sends_data)
            .map(|file_index| ReceivePosition {
                file_index,
                offset: 0,
            })
    }

    #[test]
    fn five_thousand_small_files_under_low_fd_limit() {
        let _serial = serial();
        let link = Link::new();
        let tree = Tree::new(
            (0..5000)
                .map(|i| (format!("f{i:04}"), Some(pattern(10 + i % 7, i))))
                .collect(),
        );
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        let log = OpenLog::default();
        let manifest = tree.manifest();
        let opener = log.opener(tree.dir.path().to_path_buf());
        let (mut client, server) = link.data(1);
        // Use the fast route's per-I/O deadline, even if syncing the entire
        // manifest takes much longer.
        client
            .set_io_timeout(crate::routes::DATA_IO_TIMEOUT_FAST)
            .unwrap();
        let caps = Caps::TRANSFER_CHECKPOINTS;
        // Kunci RLIMIT bersama `testkit::ws15`: satu kunci
        // untuk semua penurun batas berkas terbuka, supaya pemulihan tidak saling silang.
        let (sent, received) = crate::testkit::ws15::with_nofile_limit(64, || {
            thread::scope(|scope| {
                let receiving = scope.spawn(|| {
                    receive_with_progress(
                        TransferLink::new(server, caps),
                        &mut receiver,
                        || Ok(()),
                        |_| {},
                    )
                });
                let sent = send_on(
                    TransferLink::new(client, caps),
                    &manifest,
                    opener,
                    receiver_position(&manifest),
                    || Ok(()),
                    |_| Ok(()),
                );
                (sent, receiving.join().unwrap())
            })
        })
        .unwrap();
        sent.unwrap();
        received.unwrap();
        assert_eq!(log.opened().len(), 5000);
        assert_eq!(log.overlaps(), 0);
        assert!(receiver.is_complete());
    }

    #[derive(Debug)]
    struct SourceChanged(usize);

    impl std::fmt::Display for SourceChanged {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "source {} changed", self.0)
        }
    }

    impl std::error::Error for SourceChanged {}

    #[test]
    fn changed_source_and_custom_open_errors_are_reported() {
        let _serial = serial();
        let link = Link::new();
        let tree = mixed_tree();
        let manifest = tree.manifest();
        // Ukuran berubah setelah manifest dibuat.
        std::fs::write(tree.dir.path().join("a"), pattern(101, 1)).unwrap();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        let log = OpenLog::default();
        let opener = log.opener(tree.dir.path().to_path_buf());
        let (sent, received) = run(&link, 1, &mut receiver, |data| {
            send_with(
                data,
                &manifest,
                opener,
                receiver_position(&manifest),
                || Ok(()),
                |_| Ok(()),
            )
        });
        assert_eq!(sent.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(received.is_err());
        assert!(!receiver.is_complete());

        // Galat dari pembuka diteruskan apa adanya dan dapat di-downcast.
        let mut receiver2 = tree.receiver(&root);
        let (sent, received) = run(&link, 2, &mut receiver2, |data| {
            send_with(
                data,
                &manifest,
                |index, _| Err(io::Error::other(SourceChanged(index))),
                receiver_position(&manifest),
                || Ok(()),
                |_| Ok(()),
            )
        });
        let error = sent.unwrap_err();
        let inner = error.get_ref().unwrap().downcast_ref::<SourceChanged>();
        assert_eq!(inner.map(|e| e.0), Some(1));
        assert!(received.is_err());
    }

    #[test]
    fn resumes_at_positive_offset_on_a_new_data_connection() {
        let _serial = serial();
        let link = Link::new();
        let tree = Tree::new(vec![
            ("a".into(), Some(pattern(5 * PL + 17, 4))),
            ("b".into(), Some(pattern(PL + 3, 5))),
        ]);
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        let manifest = tree.manifest();
        let first_log = OpenLog::default();
        let opener = first_log.opener(tree.dir.path().to_path_buf());
        let (sent, received) = run(&link, 1, &mut receiver, |data| {
            send_with(
                data,
                &manifest,
                opener,
                receiver_position(&manifest),
                || Ok(()),
                abort_after(3),
            )
        });
        assert!(sent.is_err());
        assert!(received.is_err());
        let position = receiver.position().unwrap();
        assert_eq!(position.offset, 3 * PL as u64);
        // Lewat kawat (TransferAnswer.resume) lalu validasi terhadap manifest.
        let wire = resume_to_wire(receiver.position());
        assert_eq!(wire, Some((0, 3 * PL as u64)));
        let resume = resume_from_wire(wire);
        assert_eq!(resume, Some(position));
        validate_resume(&manifest, resume).unwrap();
        let second_log = OpenLog::default();
        let opener = second_log.opener(tree.dir.path().to_path_buf());
        let (sent, received) = run(&link, 2, &mut receiver, |data| {
            send_with(data, &manifest, opener, resume, || Ok(()), |_| Ok(()))
        });
        sent.unwrap();
        received.unwrap();
        assert_eq!(second_log.opened(), vec![0, 1]);
        assert!(receiver.is_complete());
        receiver.publish("out").unwrap();
        tree.assert_published(&root, "out");
    }

    #[test]
    fn resume_validation_rejects_bad_positions() {
        let tree = mixed_tree();
        let manifest = tree.manifest();
        let at = |file_index, offset| Some(ReceivePosition { file_index, offset });
        validate_resume(&manifest, None).unwrap();
        validate_resume(&manifest, at(1, 99)).unwrap();
        for bad in [at(0, 0), at(2, 0), at(1, 100), at(9, 0)] {
            assert!(validate_resume(&manifest, bad).is_err(), "{bad:?}");
        }
        assert_eq!(resume_to_wire(None), None);
        assert_eq!(resume_from_wire(None), None);
    }

    #[test]
    fn directories_and_empty_files_only_end_without_opening() {
        let _serial = serial();
        let link = Link::new();
        let tree = Tree::new(vec![
            ("d".into(), None),
            ("d/e".into(), Some(Vec::new())),
            ("z".into(), Some(Vec::new())),
        ]);
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        assert_eq!(receiver.position(), None);
        assert!(receiver.is_complete());
        let manifest = tree.manifest();
        let resume = receiver.position();
        let (sent, received) = run(&link, 1, &mut receiver, |data| {
            send_with(
                data,
                &manifest,
                |_, _| panic!("no file may be opened"),
                resume,
                || Ok(()),
                |_| panic!("no chunk expected"),
            )
        });
        sent.unwrap();
        received.unwrap();
        receiver.publish("out").unwrap();
        tree.assert_published(&root, "out");
    }

    // ---- Relay ----

    struct Rig {
        _links: (Link, Link),
        b: Connection,
        hub_in: Connection,
        hub_out: Connection,
        c: Connection,
    }

    fn rig() -> Rig {
        let (one, two) = (Link::new(), Link::new());
        let (b, hub_in) = one.data(1);
        let (hub_out, c) = two.data(1);
        Rig {
            _links: (one, two),
            b,
            hub_in,
            hub_out,
            c,
        }
    }

    // Files 0 and 3..=66 carry data. File 3 needs two chunks even when
    // resuming at byte 5. No record is sent for either empty file.
    fn checkpoint_tree() -> Tree {
        let mut items = vec![
            ("first".into(), Some(vec![1])),
            ("d".into(), None),
            ("empty".into(), Some(vec![])),
            ("d/large".into(), Some(pattern(PL + 17, 4))),
        ];
        items.extend((0..63).map(|n| (format!("d/file-{n}"), Some(vec![n]))));
        items.push(("last".into(), Some(vec![])));
        Tree::new(items)
    }

    #[test]
    fn checkpoints_are_negotiated_independently_on_each_relay_leg() {
        let _serial = serial();
        let tree = checkpoint_tree();
        let manifest = tree.manifest();
        let start = receiver_position(&manifest);
        let modes = [Caps::empty(), Caps::TRANSFER_CHECKPOINTS];
        for upstream in modes {
            for downstream in modes {
                let rig = rig();
                let dest = tempfile::tempdir().unwrap();
                let root = dest.path().canonicalize().unwrap();
                let mut receiver = tree.receiver(&root);
                let mut progressed = 0;
                let opener = OpenLog::default().opener(tree.dir.path().to_path_buf());
                let forwarded = thread::scope(|scope| {
                    let receiving = scope.spawn(|| {
                        receive_with_progress(
                            TransferLink::new(rig.c, downstream),
                            &mut receiver,
                            || Ok(()),
                            |bytes| progressed += bytes,
                        )
                    });
                    let relaying = scope.spawn(|| {
                        relay_on(
                            TransferLink::new(rig.hub_in, upstream),
                            TransferLink::new(rig.hub_out, downstream),
                            &manifest,
                            start,
                            || Ok(()),
                            |_| Ok(()),
                        )
                    });
                    send_on(
                        TransferLink::new(rig.b, upstream),
                        &manifest,
                        opener,
                        start,
                        || Ok(()),
                        |_| Ok(()),
                    )
                    .unwrap();
                    receiving.join().unwrap().unwrap();
                    relaying.join().unwrap().unwrap()
                });
                assert_eq!(forwarded, manifest.total_file_bytes());
                assert_eq!(progressed, forwarded);
                receiver.publish("out").unwrap();
                tree.assert_published(&root, "out");
            }
        }
    }

    #[test]
    fn resumed_batch_requires_the_exact_checkpoint_and_a_separate_final_ack() {
        let _serial = serial();
        let link = Link::new();
        let tree = checkpoint_tree();
        let manifest = tree.manifest();
        let start = resume_from_wire(Some((3, 5)));
        let correct: &[u8] = &[4, 0, 0, 0, 66];
        let cases = [
            (&[ACK][..], None),
            (&[4, 0, 0, 0, 65], None),
            (&[4, 0, 0, 0, 66, 0], None),
            (correct, Some(correct)),
            (correct, Some(&[ACK][..])),
        ];
        for (i, (checkpoint, last)) in cases.into_iter().enumerate() {
            let (client, mut server) = link.data(i as u8 + 1);
            let opener = OpenLog::default().opener(tree.dir.path().to_path_buf());
            let sent = thread::scope(|scope| {
                let peer = scope.spawn(move || {
                    for file_index in std::iter::once(3).chain(3..=66) {
                        let bytes = server.read_frame().unwrap();
                        let Frame::Chunk(pos, _) = decode(&bytes).unwrap() else {
                            panic!("expected chunk before checkpoint");
                        };
                        assert_eq!(pos.file_index, file_index);
                    }
                    server.write_frame(checkpoint).unwrap();
                    if let Some(reply) = last {
                        assert_eq!(server.read_frame().unwrap(), [END]);
                        server.write_frame(reply).unwrap();
                    }
                });
                let result = send_on(
                    TransferLink::new(client, Caps::TRANSFER_CHECKPOINTS),
                    &manifest,
                    opener,
                    start,
                    || Ok(()),
                    |_| Ok(()),
                );
                peer.join().unwrap();
                result
            });
            if last == Some(&[ACK][..]) {
                sent.unwrap();
            } else {
                assert_eq!(sent.unwrap_err().kind(), io::ErrorKind::InvalidData);
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn interrupted_group_flushes_only_the_verified_prefix_before_resume() {
        let _serial = serial();
        for caps in [Caps::empty(), Caps::TRANSFER_CHECKPOINTS] {
            resume_incomplete_group(caps);
        }
    }

    #[cfg(target_os = "linux")]
    fn resume_incomplete_group(caps: Caps) {
        let link = Link::new();
        let tree = Tree::new(
            (0..5)
                .map(|n| (format!("f{n}"), Some(vec![0xAB])))
                .collect(),
        );
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        let (mut client, server) = link.data(1);
        for index in 0..3 {
            client.write_frame(&chunk(index, 0, 1)).unwrap();
        }
        client.write_frame(&[END]).unwrap();
        let mut reports = Vec::new();
        let error = receive_with_progress(
            TransferLink::new(server, caps),
            &mut receiver,
            || Ok(()),
            |n| reports.push(n),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(reports.is_empty());
        assert!(!receiver.sync_pending());
        assert_eq!(resume_to_wire(receiver.position()), Some((3, 0)));
        assert!(receiver.publish("out").is_err());
        let (mut client, server) = link.data(2);
        for index in 3..5 {
            client.write_frame(&chunk(index, 0, 1)).unwrap();
        }
        client.write_frame(&[END]).unwrap();
        receive_with_progress(
            TransferLink::new(server, caps),
            &mut receiver,
            || Ok(()),
            |n| reports.push(n),
        )
        .unwrap();
        assert_eq!(client.read_frame().unwrap(), [ACK]);
        assert_eq!(reports, vec![2]);
        assert!(!receiver.sync_pending());
        receiver.publish("out").unwrap();
        tree.assert_published(&root, "out");
    }

    #[test]
    fn cancelled_checkpoint_resumes_from_the_first_unverified_file() {
        let _serial = serial();
        let link = Link::new();
        let tree = checkpoint_tree();
        let manifest = tree.manifest();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        let stop_after = manifest.total_file_bytes() - 1;
        let caps = Caps::TRANSFER_CHECKPOINTS;
        for attempt in 1..=2 {
            let (client, server) = link.data(attempt);
            let log = OpenLog::default();
            let opener = log.opener(tree.dir.path().to_path_buf());
            let start = receiver.position();
            let (sent, received) = thread::scope(|scope| {
                let receiving = scope.spawn(|| {
                    let bytes = std::cell::Cell::new(0);
                    receive_with_progress(
                        TransferLink::new(server, caps),
                        &mut receiver,
                        || {
                            if attempt == 1 && bytes.get() == stop_after {
                                Err(io::ErrorKind::ConnectionAborted.into())
                            } else {
                                Ok(())
                            }
                        },
                        |n| bytes.set(bytes.get() + n),
                    )
                });
                let sent = send_on(
                    TransferLink::new(client, caps),
                    &manifest,
                    opener,
                    start,
                    || Ok(()),
                    |_| Ok(()),
                );
                (sent, receiving.join().unwrap())
            });
            if attempt == 1 {
                assert!(sent.is_err());
                assert_eq!(
                    received.unwrap_err().kind(),
                    io::ErrorKind::ConnectionAborted
                );
                assert_eq!(resume_to_wire(receiver.position()), Some((66, 0)));
                assert_eq!(log.opened().last(), Some(&65));
            } else {
                sent.unwrap();
                received.unwrap();
                assert_eq!(log.opened(), vec![66]);
            }
        }
        receiver.publish("out").unwrap();
        tree.assert_published(&root, "out");
    }

    #[test]
    fn verification_failure_at_a_checkpoint_keeps_the_next_source_closed() {
        let _serial = serial();
        let link = Link::new();
        let tree = checkpoint_tree();
        let manifest = tree.manifest();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut hashes = tree.hashes();
        // Index 65 is the 64th non-empty file. Directory 1 has no hash.
        hashes[64][0] ^= 1;
        let mut receiver =
            Receiver::begin(&root, tree.manifest(), hashes, manifest.total_file_bytes()).unwrap();
        let log = OpenLog::default();
        let opener = log.opener(tree.dir.path().to_path_buf());
        let (client, server) = link.data(1);
        let caps = Caps::TRANSFER_CHECKPOINTS;
        thread::scope(|scope| {
            let receiving = scope.spawn(|| {
                receive_with_progress(
                    TransferLink::new(server, caps),
                    &mut receiver,
                    || Ok(()),
                    |_| {},
                )
            });
            let sent = send_on(
                TransferLink::new(client, caps),
                &manifest,
                opener,
                receiver_position(&manifest),
                || Ok(()),
                |_| Ok(()),
            );
            assert!(sent.is_err());
            assert_eq!(
                receiving.join().unwrap().unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        });
        assert_eq!(log.opened().last(), Some(&65));
        assert!(!receiver.is_complete());
        no_stage_left(&root);
    }

    #[test]
    fn relay_forwards_verified_content() {
        let _serial = serial();
        let tree = mixed_tree();
        let manifest = tree.manifest();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        let rig = rig();
        let log = OpenLog::default();
        let opener = log.opener(tree.dir.path().to_path_buf());
        let start = receiver_position(&manifest);
        let (sent, forwarded, received) = thread::scope(|scope| {
            let receiving = scope.spawn(|| receive(rig.c, &mut receiver, || Ok(())));
            let relaying =
                scope.spawn(|| relay(rig.hub_in, rig.hub_out, &manifest, start, || Ok(())));
            let sent = send_with(rig.b, &manifest, opener, start, || Ok(()), |_| Ok(()));
            (sent, relaying.join().unwrap(), receiving.join().unwrap())
        });
        sent.unwrap();
        received.unwrap();
        assert_eq!(forwarded.unwrap(), manifest.total_file_bytes());
        assert!(receiver.is_complete());
        receiver.publish("out").unwrap();
        tree.assert_published(&root, "out");
    }

    fn big_tree() -> Tree {
        Tree::new(vec![("big".into(), Some(pattern(40 * PL + 9, 7)))])
    }

    #[test]
    fn relay_fails_cleanly_when_the_sender_leg_breaks() {
        let _serial = serial();
        let tree = big_tree();
        let manifest = tree.manifest();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        let rig = rig();
        let log = OpenLog::default();
        let opener = log.opener(tree.dir.path().to_path_buf());
        let start = receiver_position(&manifest);
        let (sent, relayed, received) = thread::scope(|scope| {
            let receiving = scope.spawn(|| receive(rig.c, &mut receiver, || Ok(())));
            let relaying =
                scope.spawn(|| relay(rig.hub_in, rig.hub_out, &manifest, start, || Ok(())));
            let sent = send_with(rig.b, &manifest, opener, start, || Ok(()), abort_after(5));
            (sent, relaying.join().unwrap(), receiving.join().unwrap())
        });
        assert!(sent.is_err());
        assert!(relayed.is_err());
        assert!(received.is_err());
        assert!(!receiver.is_complete());
        receiver.cancel().unwrap();
        no_stage_left(&root);
    }

    #[test]
    fn relay_fails_cleanly_when_the_receiver_leg_breaks() {
        let _serial = serial();
        let tree = big_tree();
        let manifest = tree.manifest();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        let rig = rig();
        let log = OpenLog::default();
        let opener = log.opener(tree.dir.path().to_path_buf());
        let start = receiver_position(&manifest);
        let (sent, relayed, received) = thread::scope(|scope| {
            let receiving = scope.spawn(|| {
                let mut checks = 0;
                receive(rig.c, &mut receiver, || {
                    checks += 1;
                    if checks > 12 {
                        Err(io::ErrorKind::PermissionDenied.into())
                    } else {
                        Ok(())
                    }
                })
            });
            let relaying =
                scope.spawn(|| relay(rig.hub_in, rig.hub_out, &manifest, start, || Ok(())));
            let sent = send_with(rig.b, &manifest, opener, start, || Ok(()), |_| Ok(()));
            (sent, relaying.join().unwrap(), receiving.join().unwrap())
        });
        assert!(sent.is_err());
        assert!(relayed.is_err());
        assert!(received.is_err());
        receiver.cancel().unwrap();
        no_stage_left(&root);
    }

    #[test]
    fn relay_with_paces_every_chunk_once_and_content_stays_verified() {
        let _serial = serial();
        let tree = big_tree();
        let manifest = tree.manifest();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        let rig = rig();
        let log = OpenLog::default();
        let opener = log.opener(tree.dir.path().to_path_buf());
        let start = receiver_position(&manifest);
        let mut paced = Vec::new();
        let (sent, forwarded, received) = thread::scope(|scope| {
            let receiving = scope.spawn(|| receive(rig.c, &mut receiver, || Ok(())));
            let relaying = scope.spawn(|| {
                relay_with(
                    rig.hub_in,
                    rig.hub_out,
                    &manifest,
                    start,
                    || Ok(()),
                    |n| {
                        paced.push(n);
                        Ok(())
                    },
                )
            });
            let sent = send_with(rig.b, &manifest, opener, start, || Ok(()), |_| Ok(()));
            (sent, relaying.join().unwrap(), receiving.join().unwrap())
        });
        sent.unwrap();
        received.unwrap();
        let total = manifest.total_file_bytes();
        assert_eq!(forwarded.unwrap(), total);
        let mut expected = vec![PL; 40];
        expected.push(9);
        assert_eq!(paced, expected);
        assert_eq!(paced.iter().sum::<usize>() as u64, total);
        assert!(receiver.is_complete());
        receiver.publish("out").unwrap();
        tree.assert_published(&root, "out");
    }

    #[test]
    fn relay_with_pace_error_fails_both_legs_without_forwarding_that_chunk() {
        let _serial = serial();
        let tree = big_tree();
        let manifest = tree.manifest();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let mut receiver = tree.receiver(&root);
        let rig = rig();
        let log = OpenLog::default();
        let opener = log.opener(tree.dir.path().to_path_buf());
        let start = receiver_position(&manifest);
        let mut calls = 0usize;
        let (sent, relayed, received) = thread::scope(|scope| {
            let receiving = scope.spawn(|| receive(rig.c, &mut receiver, || Ok(())));
            let relaying = scope.spawn(|| {
                relay_with(
                    rig.hub_in,
                    rig.hub_out,
                    &manifest,
                    start,
                    || Ok(()),
                    |_| {
                        calls += 1;
                        if calls == 4 {
                            Err(io::ErrorKind::PermissionDenied.into())
                        } else {
                            Ok(())
                        }
                    },
                )
            });
            let sent = send_with(rig.b, &manifest, opener, start, || Ok(()), |_| Ok(()));
            (sent, relaying.join().unwrap(), receiving.join().unwrap())
        });
        assert_eq!(relayed.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert!(sent.is_err());
        assert!(received.is_err());
        assert_eq!(calls, 4);
        // Only the three chunks before the failing one reached the receiver.
        assert_eq!(receiver.position().map(|p| p.offset), Some(3 * PL as u64));
        assert!(!receiver.is_complete());
        receiver.cancel().unwrap();
        no_stage_left(&root);
    }

    fn chunk(index: u32, offset: u64, length: usize) -> Vec<u8> {
        let mut frame = vec![CHUNK];
        frame.extend_from_slice(&index.to_be_bytes());
        frame.extend_from_slice(&offset.to_be_bytes());
        frame.extend(std::iter::repeat_n(0xAB, length));
        frame
    }

    #[test]
    fn relay_rejects_deviating_frames_from_the_sender() {
        let _serial = serial();
        let tree = Tree::new(vec![
            ("d".into(), None),
            ("x".into(), Some(pattern(PL + 10, 8))),
            ("y".into(), Some(pattern(20, 9))),
        ]);
        let manifest = tree.manifest();
        let first = |offset| {
            Some(ReceivePosition {
                file_index: 1,
                offset,
            })
        };
        // (resume yang dipakai relay, frame menyimpang)
        let cases: Vec<(Option<ReceivePosition>, Vec<u8>)> = vec![
            (first(0), chunk(1, 5, 10)),                 // offset tidak berurutan
            (first(0), chunk(2, 0, 10)),                 // indeks melompat
            (first(0), chunk(0, 0, 10)),                 // indeks direktori
            (first(PL as u64), chunk(1, PL as u64, 11)), // melampaui ukuran berkas
            (first(0), chunk(9, 0, 10)),                 // indeks tak dikenal
            (first(PL as u64), chunk(1, 0, 10)),         // bukan dari resume
            (first(0), vec![END]),                       // END sebelum waktunya
            (first(0), vec![ACK]),                       // ACK dari pengirim
            (first(0), vec![9, 9]),                      // Unknown tag
            (first(0), chunk(1, 0, 0)),                  // chunk kosong
            (None, chunk(1, 0, 10)),                     // chunk padahal sudah lengkap
        ];
        for (resume, frame) in cases {
            let dest = tempfile::tempdir().unwrap();
            let root = dest.path().canonicalize().unwrap();
            let mut receiver = tree.receiver(&root);
            let rig = rig();
            let (relayed, received) = thread::scope(|scope| {
                let receiving = scope.spawn(|| receive(rig.c, &mut receiver, || Ok(())));
                let mut b = rig.b;
                let attacker = scope.spawn(move || {
                    let _ = b.write_frame(&frame);
                    let _ = b.read_frame();
                });
                let relayed = relay(rig.hub_in, rig.hub_out, &manifest, resume, || Ok(()));
                attacker.join().unwrap();
                (relayed, receiving.join().unwrap())
            });
            assert_eq!(relayed.unwrap_err().kind(), io::ErrorKind::InvalidData);
            assert!(received.is_err());
            receiver.cancel().unwrap();
            no_stage_left(&root);
        }
    }

    // ---- E2E: build_manifest -> send_with -> receive -> publish_entries ----

    use crate::testkit::ws15::{make_tree, sample_tree, tree_digest, TreeItem};
    use crate::transfer_manifest::build_manifest;
    use crate::transfer_storage::{prepare_receive_dir, PublishAction, PublishOutcome};

    /// Seluruh pipa nyata untuk `paths`; mengembalikan penerima yang lengkap
    /// (belum diterbitkan) dan jumlah entri yang dilewati pemindai sumber.
    fn e2e_transfer(link: &Link, offer: u8, paths: &[PathBuf], dest: &Path) -> (Receiver, usize) {
        let (manifest, hashes, set) = build_manifest(paths).unwrap();
        let mut receiver =
            Receiver::begin(dest, manifest.clone(), hashes, manifest.total_file_bytes()).unwrap();
        let (sent, received) = run(link, offer, &mut receiver, |data| {
            send_with(
                data,
                &manifest,
                |index, _| set.open(index),
                receiver_position(&manifest),
                || Ok(()),
                |_| Ok(()),
            )
        });
        sent.unwrap();
        received.unwrap();
        assert!(receiver.is_complete());
        (receiver, set.skipped().len())
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        out.sort();
        out
    }

    /// Dua entri tingkat atas ("one", "two") dan tujuan yang sudah berisi "two".
    /// Mengembalikan (sumber, tujuan, akar tujuan, penerima, indeks one, indeks two).
    fn conflict_setup(
        link: &Link,
        offer: u8,
    ) -> (
        tempfile::TempDir,
        tempfile::TempDir,
        PathBuf,
        Receiver,
        u32,
        u32,
    ) {
        let src = tempfile::tempdir().unwrap();
        make_tree(
            src.path(),
            &[
                TreeItem::file("one/isi.txt", &pattern(PL + 3, 7)),
                TreeItem::file("two", b"dua-baru"),
            ],
        )
        .unwrap();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        std::fs::write(root.join("two"), b"dua-asli").unwrap();
        let paths = [src.path().join("one"), src.path().join("two")];
        let (receiver, _) = e2e_transfer(link, offer, &paths, &root);
        let tops = receiver.top_level();
        assert_eq!(tops.len(), 2);
        let (one, two) = (tops[0].0, tops[1].0);
        assert_eq!((tops[0].1.as_str(), tops[1].1.as_str()), ("one", "two"));
        (src, dest, root, receiver, one, two)
    }

    fn assert_one_published(root: &Path) {
        assert_eq!(
            std::fs::read(root.join("one/isi.txt")).unwrap(),
            pattern(PL + 3, 7)
        );
    }

    #[test]
    fn e2e_sample_tree_roundtrips_through_the_real_pipeline() {
        let _serial = serial();
        let link = Link::new();
        let src = tempfile::tempdir().unwrap();
        let tree = src.path().join("sample");
        std::fs::create_dir(&tree).unwrap();
        sample_tree(&tree).unwrap();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let (mut receiver, skipped) = e2e_transfer(&link, 1, std::slice::from_ref(&tree), &root);
        assert_eq!(skipped, 1, "tautan simbolis harus dilewati");
        let top = receiver.top_level();
        assert_eq!(top.len(), 1);
        let results = receiver.publish_entries(&[], || Ok(())).unwrap();
        assert_eq!(
            results,
            vec![(top[0].0, PublishOutcome::Published { renamed: None })]
        );
        let copied = root.join("sample");
        assert!(!copied.join("tautan").exists());
        assert_eq!(tree_digest(&copied).unwrap(), tree_digest(&tree).unwrap());
        assert!(tree_digest(&copied).unwrap().len() >= 10);
        no_stage_left(&root);
        assert_eq!(names(&root), vec!["sample".to_owned()]);
    }

    #[test]
    fn e2e_conflict_then_rename_skip_or_cancel() {
        let _serial = serial();
        let link = Link::new();

        // Konflik awal + Rename: keduanya ada, isi benar.
        let (_src, _dest, root, mut receiver, one, two) = conflict_setup(&link, 1);
        let first = receiver.publish_entries(&[], || Ok(())).unwrap();
        assert_eq!(
            first,
            vec![
                (one, PublishOutcome::Published { renamed: None }),
                (two, PublishOutcome::Conflict)
            ]
        );
        assert_eq!(receiver.pending(), vec![two]);
        assert_one_published(&root);
        assert_eq!(std::fs::read(root.join("two")).unwrap(), b"dua-asli");
        let second = receiver
            .publish_entries(
                &[(two, PublishAction::Rename("dua-baru".into()))],
                || Ok(()),
            )
            .unwrap();
        assert_eq!(
            second,
            vec![(
                two,
                PublishOutcome::Published {
                    renamed: Some("dua-baru".into())
                }
            )]
        );
        assert_eq!(std::fs::read(root.join("two")).unwrap(), b"dua-asli");
        assert_eq!(std::fs::read(root.join("dua-baru")).unwrap(), b"dua-baru");
        assert_one_published(&root);
        assert!(receiver.pending().is_empty());
        no_stage_left(&root);
        assert_eq!(names(&root), vec!["dua-baru", "one", "two"]);

        // Skip: entri asli tak berubah, staging bersih.
        let (_src, _dest, root, mut receiver, one, two) = conflict_setup(&link, 2);
        receiver.publish_entries(&[], || Ok(())).unwrap();
        let skipped = receiver
            .publish_entries(&[(two, PublishAction::Skip)], || Ok(()))
            .unwrap();
        assert_eq!(skipped, vec![(two, PublishOutcome::Skipped)]);
        assert_eq!(
            receiver.outcomes(),
            vec![
                (one, PublishOutcome::Published { renamed: None }),
                (two, PublishOutcome::Skipped)
            ]
        );
        assert_eq!(std::fs::read(root.join("two")).unwrap(), b"dua-asli");
        assert_one_published(&root);
        no_stage_left(&root);
        assert_eq!(names(&root), vec!["one", "two"]);

        // Batal: entri 1 tetap terbit, entri 2 tetap asli, tidak ada sisa staging.
        let (_src, _dest, root, mut receiver, _, _) = conflict_setup(&link, 3);
        receiver.publish_entries(&[], || Ok(())).unwrap();
        receiver.cancel().unwrap();
        assert_one_published(&root);
        assert_eq!(std::fs::read(root.join("two")).unwrap(), b"dua-asli");
        no_stage_left(&root);
        assert_eq!(names(&root), vec!["one", "two"]);
    }

    #[test]
    fn e2e_authorization_withdrawn_mid_publication() {
        let _serial = serial();
        let link = Link::new();
        let src = tempfile::tempdir().unwrap();
        make_tree(
            src.path(),
            &[
                TreeItem::file("a", b"aa"),
                TreeItem::file("b", b"bb"),
                TreeItem::file("c", b"cc"),
            ],
        )
        .unwrap();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let paths: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| src.path().join(n)).collect();
        let (mut receiver, _) = e2e_transfer(&link, 1, &paths, &root);
        let tops = receiver.top_level();
        let mut calls = 0;
        let error = receiver
            .publish_entries(&[], || {
                calls += 1;
                if calls > 1 {
                    Err(io::ErrorKind::PermissionDenied.into())
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(calls, 2);
        assert_eq!(
            receiver.outcomes(),
            vec![(tops[0].0, PublishOutcome::Published { renamed: None })]
        );
        assert_eq!(receiver.pending(), vec![tops[1].0, tops[2].0]);
        assert_eq!(
            names(&root)
                .iter()
                .filter(|n| !n.starts_with(".tetituts-"))
                .count(),
            1
        );
        assert_eq!(std::fs::read(root.join("a")).unwrap(), b"aa");
        assert!(!root.join("b").exists() && !root.join("c").exists());
        receiver.cancel().unwrap();
        no_stage_left(&root);
        assert_eq!(names(&root), vec!["a"]);
    }

    #[test]
    fn e2e_republishing_after_the_last_rename_is_idempotent() {
        let _serial = serial();
        let link = Link::new();
        let src = tempfile::tempdir().unwrap();
        make_tree(
            src.path(),
            &[
                TreeItem::file("x/in.txt", b"isi"),
                TreeItem::file("y", b"why"),
            ],
        )
        .unwrap();
        let dest = tempfile::tempdir().unwrap();
        let root = dest.path().canonicalize().unwrap();
        let paths = [src.path().join("x"), src.path().join("y")];
        let (mut receiver, _) = e2e_transfer(&link, 1, &paths, &root);
        let first = receiver.publish_entries(&[], || Ok(())).unwrap();
        assert_eq!(first.len(), 2);
        let outcomes = receiver.outcomes();
        assert_eq!(outcomes, first);
        // Panggilan ulang (mis. setelah koneksi putus tepat sesudah rename terakhir).
        let again = receiver
            .publish_entries(&[], || panic!("tidak boleh meminta izin lagi"))
            .unwrap();
        assert!(again.is_empty());
        let again = receiver
            .publish_entries(
                &[(first[0].0, PublishAction::Rename("x (1)".into()))],
                || panic!("tidak boleh meminta izin lagi"),
            )
            .unwrap();
        assert!(again.is_empty());
        assert_eq!(receiver.outcomes(), outcomes);
        assert!(receiver.pending().is_empty());
        assert_eq!(names(&root), vec!["x", "y"]);
        assert_eq!(std::fs::read(root.join("x/in.txt")).unwrap(), b"isi");
        assert_eq!(std::fs::read(root.join("y")).unwrap(), b"why");
        receiver.cancel().unwrap();
        no_stage_left(&root);
        assert_eq!(names(&root), vec!["x", "y"]);
    }

    #[test]
    fn e2e_group_writable_destination_gets_private_subfolder() {
        use std::os::unix::fs::PermissionsExt;
        let _serial = serial();
        let link = Link::new();
        let src = tempfile::tempdir().unwrap();
        make_tree(src.path(), &[TreeItem::file("k/f.txt", b"kiriman")]).unwrap();
        let dest = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dest.path(), std::fs::Permissions::from_mode(0o775)).unwrap();
        let prepared = prepare_receive_dir(dest.path()).unwrap();
        assert_eq!(
            prepared,
            dest.path().canonicalize().unwrap().join("Tetituts")
        );
        let mode = std::fs::metadata(&prepared).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        let (mut receiver, _) = e2e_transfer(&link, 1, &[src.path().join("k")], &prepared);
        let results = receiver.publish_entries(&[], || Ok(())).unwrap();
        assert_eq!(results[0].1, PublishOutcome::Published { renamed: None });
        assert_eq!(std::fs::read(prepared.join("k/f.txt")).unwrap(), b"kiriman");
        no_stage_left(&prepared);
        assert_eq!(names(&prepared), vec!["k"]);
    }
}
