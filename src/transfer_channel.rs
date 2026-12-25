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
mod tests;
