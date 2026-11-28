//! Framed data for one accepted offer. The caller binds each fresh connection
//! to that offer and negotiates the receiver's current position on control.
//! `authorize` checks live permission and cancellation. An in-flight operation
//! may finish. Use the connection's ShutdownHandle to interrupt blocked network
//! I/O. Recheck local authorization before publishing and never publish on cancellation.

use crate::transfer_manifest::{EntryKind, ValidatedManifest};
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

fn accept_frame(receiver: &mut Receiver, frame: Frame<'_>) -> io::Result<bool> {
    match frame {
        Frame::Chunk(position, data) => {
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
    mut connection: Connection,
    receiver: &mut Receiver,
    mut authorize: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    require_data(&connection)?;
    loop {
        authorize()?;
        let bytes = connection.read_frame()?;
        authorize()?;
        if accept_frame(receiver, decode(&bytes)?)? {
            authorize()?;
            connection.write_frame(&[ACK])?;
            return authorize();
        }
    }
}

/// File handles are indexed by manifest entry. Directories need no handle.
/// A negotiated position of None means the receiver already has all bytes.
/// Success requires the receiver's terminal verification acknowledgement.
pub fn send(
    mut connection: Connection,
    manifest: &ValidatedManifest,
    files: &mut [Option<File>],
    resume: Option<ReceivePosition>,
    mut authorize: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    require_data(&connection)?;
    let entries = manifest.entries();
    if files.len() != entries.len() {
        return Err(invalid("source handle list differs from manifest"));
    }
    if let Some(position) = resume {
        let first = entries
            .get(position.file_index)
            .ok_or_else(|| invalid("unknown resume index"))?;
        if first.kind != EntryKind::File || position.offset >= first.size {
            return Err(invalid("invalid resume offset"));
        }
        let mut frame = vec![0; HEADER + PAYLOAD_LIMIT];
        frame[0] = CHUNK;
        for index in position.file_index..entries.len() {
            let entry = &entries[index];
            if entry.kind != EntryKind::File || entry.size == 0 {
                continue;
            }
            let file = files[index]
                .as_mut()
                .ok_or_else(|| invalid("missing source handle"))?;
            authorize()?;
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.len() != entry.size {
                return Err(invalid("source differs from offered file"));
            }
            let mut offset = if index == position.file_index {
                position.offset
            } else {
                0
            };
            file.seek(SeekFrom::Start(offset))?;
            frame[1..5].copy_from_slice(&(index as u32).to_be_bytes());
            while offset < entry.size {
                let length = (entry.size - offset).min(PAYLOAD_LIMIT as u64) as usize;
                frame[5..HEADER].copy_from_slice(&offset.to_be_bytes());
                authorize()?;
                file.read_exact(&mut frame[HEADER..HEADER + length])?;
                authorize()?;
                connection.write_frame(&frame[..HEADER + length])?;
                offset += length as u64;
            }
        }
    }
    authorize()?;
    connection.write_frame(&[END])?;
    authorize()?;
    let reply = connection.read_frame()?;
    authorize()?;
    match decode(&reply)? {
        Frame::Ack => Ok(()),
        _ => Err(invalid("expected verification acknowledgement")),
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::transfer_manifest::{validate, ManifestEntry};
    use ring::digest::{digest, SHA256};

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
        let hash = digest(&SHA256, b"ab").as_ref().try_into().unwrap();
        let mut receiver = Receiver::begin(&path, manifest, vec![hash], 2).unwrap();
        let mut chunk = vec![0; HEADER];
        chunk[0] = CHUNK;
        assert!(decode(&chunk).is_err());
        chunk.push(b'a');
        assert!(!accept_frame(&mut receiver, decode(&chunk).unwrap()).unwrap());
        assert!(accept_frame(&mut receiver, decode(&chunk).unwrap()).is_err());
        assert!(accept_frame(&mut receiver, decode(&[END]).unwrap()).is_err());
        chunk[HEADER - 1] = 1;
        chunk[HEADER] = b'b';
        chunk.push(b'c');
        assert!(accept_frame(&mut receiver, decode(&chunk).unwrap()).is_err());
        chunk.pop();
        assert!(!accept_frame(&mut receiver, decode(&chunk).unwrap()).unwrap());
        assert!(accept_frame(&mut receiver, decode(&[END]).unwrap()).unwrap());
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
        let hash = digest(&SHA256, &bytes).as_ref().try_into().unwrap();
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
            for attempt in 0..2 {
                let mut data = accept();
                data.bind_data(&control, [attempt; 16]).unwrap();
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
        let mut source = tempfile::tempfile().unwrap();
        source.write_all(&bytes).unwrap();
        let mut handles = [Some(source)];
        for attempt in 0..2 {
            let mut data = connect(Channel::Data);
            data.bind_data(&control, [attempt; 16]).unwrap();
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
}
