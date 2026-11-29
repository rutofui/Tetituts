//! Receiver-side control for a locally authorized, mutually authenticated connection.
//! Run one target on a dedicated worker per desktop. Feed takeover, lock and
//! revocation into its stop channel. Native dispatch must return promptly.
//! The controller paces its heartbeat responses (e.g. one third of the lease).
use crate::lease::{Control, Input, Receiver};
use crate::proto::{FrameTag, InputKind};
use crate::transport::{Channel, Connection};
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::BTreeSet;
use std::io;
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

pub type SessionId = [u8; 16];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    Grant {
        id: SessionId,
    },
    Challenge {
        id: SessionId,
        nonce: [u8; 16],
    },
    Response {
        id: SessionId,
        nonce: [u8; 16],
    },
    Input {
        id: SessionId,
        seq: u64,
        event: Input,
    },
    End {
        id: SessionId,
    },
}

// Wire bytes come from `proto::{FrameTag, InputKind}` (two separate number spaces:
// frame tag 1-7, input payload kind 0-6).
const GRANT: u8 = FrameTag::Grant.as_u8();
const CHALLENGE: u8 = FrameTag::Challenge.as_u8();
const RESPONSE: u8 = FrameTag::Response.as_u8();
const INPUT: u8 = FrameTag::Input.as_u8();
const END: u8 = FrameTag::End.as_u8();
const KEY_DOWN: u8 = InputKind::KeyDown.as_u8();
const BUTTON_DOWN: u8 = InputKind::ButtonDown.as_u8();
const BUTTON_UP: u8 = InputKind::ButtonUp.as_u8();
const MOTION: u8 = InputKind::Motion.as_u8();
const SCROLL: u8 = InputKind::Scroll.as_u8();
const MOVE_TO: u8 = InputKind::MoveTo.as_u8();

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid control frame")
}

impl Frame {
    pub fn encode(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(34);
        let (tag, id) = match self {
            Self::Grant { id } => (GRANT, id),
            Self::Challenge { id, .. } => (CHALLENGE, id),
            Self::Response { id, .. } => (RESPONSE, id),
            Self::Input { id, .. } => (INPUT, id),
            Self::End { id } => (END, id),
        };
        bytes.push(tag);
        bytes.extend(id);
        match self {
            Self::Challenge { nonce, .. } | Self::Response { nonce, .. } => bytes.extend(nonce),
            Self::Input { seq, event, .. } => {
                bytes.extend(seq.to_be_bytes());
                match event {
                    Input::Down(control) | Input::Up(control) => {
                        let (tag, code) = match control {
                            Control::Key(code) => (KEY_DOWN, code),
                            Control::Button(code) => (BUTTON_DOWN, code),
                        };
                        bytes.push(tag + u8::from(matches!(event, Input::Up(_))));
                        bytes.extend(code.to_be_bytes());
                    }
                    Input::Motion { dx, dy } | Input::Scroll { dx, dy } => {
                        bytes.push(if matches!(event, Input::Motion { .. }) {
                            MOTION
                        } else {
                            SCROLL
                        });
                        bytes.extend(dx.to_be_bytes());
                        bytes.extend(dy.to_be_bytes());
                    }
                    Input::MoveTo { monitor, x, y } => {
                        bytes.push(MOVE_TO);
                        bytes.extend(monitor.to_be_bytes());
                        bytes.extend(x.to_be_bytes());
                        bytes.extend(y.to_be_bytes());
                    }
                }
            }
            _ => {}
        }
        bytes
    }

    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let (tag, rest) = bytes.split_first().ok_or_else(invalid)?;
        let (id, tail) = rest.split_first_chunk::<16>().ok_or_else(invalid)?;
        let id = *id;
        Ok(match (*tag, tail) {
            (GRANT, []) => Self::Grant { id },
            (END, []) => Self::End { id },
            (CHALLENGE | RESPONSE, tail) => {
                let nonce = tail.try_into().map_err(|_| invalid())?;
                if *tag == CHALLENGE {
                    Self::Challenge { id, nonce }
                } else {
                    Self::Response { id, nonce }
                }
            }
            (INPUT, tail) => {
                let (seq, payload) = tail.split_first_chunk::<8>().ok_or_else(invalid)?;
                let seq = u64::from_be_bytes(*seq);
                let event = match *payload {
                    [kind @ KEY_DOWN..=BUTTON_UP, hi, lo] => {
                        let code = u16::from_be_bytes([hi, lo]);
                        let control = if kind < 2 {
                            Control::Key(code)
                        } else {
                            Control::Button(code)
                        };
                        if kind % 2 == 0 {
                            Input::Down(control)
                        } else {
                            Input::Up(control)
                        }
                    }
                    [kind @ MOTION..=SCROLL, a, b, c, d, e, f, g, h] => {
                        let dx = i32::from_be_bytes([a, b, c, d]);
                        let dy = i32::from_be_bytes([e, f, g, h]);
                        if kind == MOTION {
                            Input::Motion { dx, dy }
                        } else {
                            Input::Scroll { dx, dy }
                        }
                    }
                    [MOVE_TO, m0, m1, x0, x1, y0, y1] => Input::MoveTo {
                        monitor: u16::from_be_bytes([m0, m1]),
                        x: u16::from_be_bytes([x0, x1]),
                        y: u16::from_be_bytes([y0, y1]),
                    },
                    _ => return Err(invalid()),
                };
                Self::Input { id, seq, event }
            }
            _ => return Err(invalid()),
        })
    }
}

fn random_id() -> io::Result<SessionId> {
    let mut id = [0; 16];
    SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| io::Error::other("secure randomness unavailable"))?;
    Ok(id)
}

pub struct ControlTarget {
    lease: Receiver,
    pending: BTreeSet<Control>,
}

impl ControlTarget {
    pub fn has_pending_releases(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn new(lifetime: Duration) -> Option<Self> {
        Some(Self {
            lease: Receiver::new(lifetime)?,
            pending: BTreeSet::new(),
        })
    }

    /// Failed releases stay owned by this target. Retry on the same desktop.
    pub fn retry_releases(
        &mut self,
        mut apply: impl FnMut(Input) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut failure = None;
        self.pending
            .retain(|control| match apply(Input::Up(*control)) {
                Ok(()) => false,
                Err(err) => {
                    failure = Some(err);
                    true
                }
            });
        failure.map_or(Ok(()), Err)
    }

    /// Call only after local approval of this connection's peer and direction.
    /// Dropping the stop sender or sending a unit requests local takeover.
    pub fn run_authorized(
        &mut self,
        mut connection: Connection,
        stop: mpsc::Receiver<()>,
        mut apply: impl FnMut(Input) -> io::Result<()>,
    ) -> io::Result<()> {
        if connection.channel() != Channel::Control {
            return Err(invalid());
        }
        self.retry_releases(&mut apply)?;
        if stop.try_recv() != Err(TryRecvError::Empty) {
            return Ok(());
        }
        let socket = connection.shutdown_handle()?;
        let id = random_id()?;
        let mut nonce = random_id()?;
        let now = Instant::now();
        let session = self
            .lease
            .grant(u64::from_be_bytes(id[..8].try_into().unwrap()), now)
            .ok_or_else(|| io::Error::other("cannot grant control lease"))?;
        if !self.lease.challenge(session, nonce, now) {
            self.pending.extend(self.lease.cancel(session));
            return Err(invalid());
        }
        let (incoming, frames) = mpsc::sync_channel(0);
        let (reply, outgoing) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().spawn(move || -> io::Result<()> {
            connection.write_frame(&Frame::Grant { id }.encode())?;
            connection.write_frame(&Frame::Challenge { id, nonce }.encode())?;
            loop {
                let frame = Frame::decode(&connection.read_frame()?)?;
                if incoming.send(frame).is_err() {
                    break;
                }
                match outgoing.recv() {
                    Ok(Some(frame)) => connection.write_frame(&Frame::encode(frame))?,
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
            Ok(())
        });
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => {
                self.pending.extend(self.lease.cancel(session));
                return Err(error);
            }
        };
        let mut network_ended = false;
        let result = (|| loop {
            if stop.try_recv() != Err(TryRecvError::Empty) {
                return Ok(());
            }
            let deadline = self.lease.deadline().unwrap();
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let frame = match frames.recv_timeout(remaining.min(Duration::from_millis(10))) {
                Ok(frame) => frame,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    network_ended = true;
                    return Ok(());
                }
            };
            if stop.try_recv() != Err(TryRecvError::Empty) {
                return Ok(());
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let response = match frame {
                Frame::Input {
                    id: peer,
                    seq,
                    event,
                } if peer == id => {
                    self.lease.input(session, seq, event, now, &mut apply)?;
                    None
                }
                Frame::Response {
                    id: peer,
                    nonce: received,
                } if peer == id => {
                    if !self.lease.renew(session, received, now) {
                        return Err(invalid());
                    }
                    nonce = random_id()?;
                    if !self.lease.challenge(session, nonce, now) {
                        return Err(invalid());
                    }
                    Some(Frame::Challenge { id, nonce })
                }
                Frame::End { id: peer } if peer == id => return Ok(()),
                _ => return Err(invalid()),
            };
            reply
                .send(response)
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
        })();
        self.pending.extend(self.lease.cancel(session));
        let cleanup = self.retry_releases(apply);
        drop(reply);
        drop(frames);
        let _ = socket.shutdown();
        let network = worker
            .join()
            .map_err(|_| io::Error::other("control network worker panicked"))?;
        cleanup
            .and(result)
            .and(if network_ended { network } else { Ok(()) })
    }
}

/// Connect a local source (prefer a bounded sync_channel) to a granted session.
/// Dropping the input sender finishes queued events. For immediate takeover, send
/// to the separate stop channel (or drop its sender) and interrupt blocked
/// socket I/O via the connection shutdown handle. Set heartbeat below the lease.
pub fn run_controller(
    mut connection: Connection,
    local: mpsc::Receiver<Input>,
    stop: mpsc::Receiver<()>,
    heartbeat: Duration,
) -> io::Result<()> {
    if connection.channel() != Channel::Control || heartbeat.is_zero() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let Frame::Grant { id } = Frame::decode(&connection.read_frame()?)? else {
        return Err(invalid());
    };
    let cancelled = || stop.try_recv() != Err(TryRecvError::Empty);
    let mut seq = 0u64;
    loop {
        if cancelled() {
            return connection.write_frame(&Frame::End { id }.encode());
        }
        let Frame::Challenge { id: peer, nonce } = Frame::decode(&connection.read_frame()?)? else {
            return Err(invalid());
        };
        if peer != id {
            return Err(invalid());
        }
        let deadline = Instant::now()
            .checked_add(heartbeat)
            .ok_or(io::ErrorKind::InvalidInput)?;
        loop {
            if cancelled() {
                return connection.write_frame(&Frame::End { id }.encode());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match local.recv_timeout(remaining.min(Duration::from_millis(10))) {
                Ok(event) => {
                    if cancelled() {
                        return connection.write_frame(&Frame::End { id }.encode());
                    }
                    connection.write_frame(&Frame::Input { id, seq, event }.encode())?;
                    seq = seq
                        .checked_add(1)
                        .ok_or_else(|| io::Error::other("input sequence exhausted"))?;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return connection.write_frame(&Frame::End { id }.encode());
                }
                Err(RecvTimeoutError::Timeout) => continue,
            }
        }
        connection.write_frame(&Frame::Response { id, nonce }.encode())?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::Credentials;
    use rcgen::{generate_simple_self_signed, CertifiedKey, KeyPair};
    use rustls::pki_types::{PrivatePkcs8KeyDer, ServerName};
    use std::net::{TcpListener, TcpStream};

    const KEY: Control = Control::Key(4);
    const TIMEOUT: Duration = Duration::from_secs(5);

    fn pair() -> (Connection, Connection) {
        fn credentials(a: &CertifiedKey<KeyPair>, b: &CertifiedKey<KeyPair>) -> Credentials {
            Credentials {
                certificate: a.cert.der().clone(),
                key: PrivatePkcs8KeyDer::from(a.signing_key.serialize_der()).into(),
                peer: b.cert.der().clone(),
            }
        }
        let a = generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let b = generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let (client, server) = (credentials(&a, &b), credentials(&b, &a));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let target = thread::spawn(move || {
            server
                .accept(listener.accept().unwrap().0, TIMEOUT)
                .unwrap()
        });
        let source = client
            .connect(
                TcpStream::connect(address).unwrap(),
                ServerName::try_from("localhost").unwrap(),
                Channel::Control,
                TIMEOUT,
            )
            .unwrap();
        (source, target.join().unwrap())
    }

    fn grant(client: &mut Connection) -> (SessionId, [u8; 16]) {
        let Frame::Grant { id } = Frame::decode(&client.read_frame().unwrap()).unwrap() else {
            panic!()
        };
        let Frame::Challenge { id: peer, nonce } =
            Frame::decode(&client.read_frame().unwrap()).unwrap()
        else {
            panic!()
        };
        assert_eq!(peer, id);
        (id, nonce)
    }

    #[test]
    fn exact_wire_forms() {
        let id = [9; 16];
        let mut frames = vec![
            Frame::Grant { id },
            Frame::End { id },
            Frame::Challenge { id, nonce: id },
            Frame::Response { id, nonce: id },
        ];
        for event in [
            Input::Down(KEY),
            Input::Up(KEY),
            Input::Down(Control::Button(7)),
            Input::Up(Control::Button(7)),
            Input::Motion {
                dx: i32::MIN,
                dy: i32::MAX,
            },
            Input::Scroll { dx: 1, dy: -1 },
            Input::MoveTo {
                monitor: 0x0102,
                x: 0x0304,
                y: 0xfffe,
            },
        ] {
            frames.push(Frame::Input {
                id,
                seq: u64::MAX,
                event,
            });
        }
        for frame in frames {
            let mut bytes = frame.encode();
            assert_eq!(Frame::decode(&bytes).unwrap(), frame);
            for end in 0..bytes.len() {
                assert!(Frame::decode(&bytes[..end]).is_err());
            }
            bytes.push(0);
            assert!(Frame::decode(&bytes).is_err());
        }
    }

    #[test]
    fn move_to_exact_bytes_and_malformed_payloads() {
        let id = [9; 16];
        let frame = Frame::Input {
            id,
            seq: 0x0102_0304_0506_0708,
            event: Input::MoveTo {
                monitor: 0x0102,
                x: 0x0304,
                y: 0xfffe,
            },
        };
        let mut expected = vec![4];
        expected.extend(id);
        expected.extend([1, 2, 3, 4, 5, 6, 7, 8]);
        expected.extend([6, 1, 2, 3, 4, 0xff, 0xfe]);
        assert_eq!(frame.encode(), expected);
        assert_eq!(Frame::decode(&expected).unwrap(), frame);
        // Truncated payload (every length short of full) and trailing byte.
        for cut in 1..=6 {
            assert!(Frame::decode(&expected[..expected.len() - cut]).is_err());
        }
        expected.push(0);
        assert!(Frame::decode(&expected).is_err());
        // Broadcast sentinel survives a round trip.
        let broadcast = Frame::Input {
            id,
            seq: 1,
            event: Input::MoveTo {
                monitor: 0xFFFF,
                x: 0,
                y: 65535,
            },
        };
        assert_eq!(Frame::decode(&broadcast.encode()).unwrap(), broadcast);
        // Frame tags 6 and 7 are reserved for other modules.
        for tag in [FrameTag::Msg.as_u8(), FrameTag::Part.as_u8()] {
            let mut bytes = vec![tag];
            bytes.extend(id);
            assert!(Frame::decode(&bytes).is_err());
        }
    }

    #[test]
    fn heartbeat_replay_input_replay_and_pending_cleanup() {
        let (mut client, server) = pair();
        let (_hold, stop) = mpsc::channel();
        let task = thread::spawn(move || {
            let mut target = ControlTarget::new(TIMEOUT).unwrap();
            let mut applied = Vec::new();
            let result = target.run_authorized(server, stop, |event| {
                applied.push(event);
                if event == Input::Up(KEY) {
                    return Err(io::Error::other("uncertain release"));
                }
                Ok(())
            });
            assert_eq!(result.unwrap_err().to_string(), "uncertain release");
            target
                .retry_releases(|event| {
                    applied.push(event);
                    Ok(())
                })
                .unwrap();
            assert_eq!(applied, [Input::Down(KEY), Input::Up(KEY), Input::Up(KEY)]);
        });
        let (id, nonce) = grant(&mut client);
        for event in [Input::Down(KEY), Input::Up(KEY)] {
            client
                .write_frame(&Frame::Input { id, seq: 1, event }.encode())
                .unwrap();
        }
        let response = Frame::Response { id, nonce }.encode();
        client.write_frame(&response).unwrap();
        let Frame::Challenge { nonce: next, .. } =
            Frame::decode(&client.read_frame().unwrap()).unwrap()
        else {
            panic!()
        };
        assert_ne!(next, nonce);
        client.write_frame(&response).unwrap();
        task.join().unwrap();
    }

    #[test]
    fn idle_deadline_or_takeover_releases_with_open_socket() {
        for takeover in [false, true] {
            let (mut client, server) = pair();
            let (signal, stop) = mpsc::channel();
            let (applied, events) = mpsc::channel();
            let ttl = if takeover {
                TIMEOUT
            } else {
                Duration::from_millis(250)
            };
            let task = thread::spawn(move || {
                ControlTarget::new(ttl)
                    .unwrap()
                    .run_authorized(server, stop, |event| {
                        applied.send(event).unwrap();
                        Ok(())
                    })
            });
            let (id, _) = grant(&mut client);
            client
                .write_frame(
                    &Frame::Input {
                        id,
                        seq: 0,
                        event: Input::Down(KEY),
                    }
                    .encode(),
                )
                .unwrap();
            assert_eq!(events.recv_timeout(TIMEOUT).unwrap(), Input::Down(KEY));
            if takeover {
                signal.send(()).unwrap();
            }
            assert_eq!(
                events.recv_timeout(Duration::from_secs(2)).unwrap(),
                Input::Up(KEY)
            );
            let result = task.join().unwrap();
            if takeover {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
            }
        }
    }

    #[test]
    fn controller_end_cleans_up_and_malformed_or_disconnect_fails() {
        for mode in 0..4 {
            let (mut client, server) = pair();
            let (_hold, stop) = mpsc::channel();
            let task = thread::spawn(move || {
                let mut events = Vec::new();
                let result =
                    ControlTarget::new(TIMEOUT)
                        .unwrap()
                        .run_authorized(server, stop, |event| {
                            events.push(event);
                            Ok(())
                        });
                (result, events)
            });
            if mode == 0 || mode == 3 {
                let (send, local) = mpsc::sync_channel(1);
                send.send(Input::Down(KEY)).unwrap();
                drop(send);
                let (cancel, signal) = mpsc::channel();
                if mode == 3 {
                    cancel.send(()).unwrap();
                }
                run_controller(client, local, signal, Duration::from_millis(30)).unwrap();
            } else {
                let (id, _) = grant(&mut client);
                client
                    .write_frame(
                        &Frame::Input {
                            id,
                            seq: 0,
                            event: Input::Down(KEY),
                        }
                        .encode(),
                    )
                    .unwrap();
                if mode == 1 {
                    client.write_frame(&[0xff]).unwrap();
                }
                drop(client);
            }
            let (result, events) = task.join().unwrap();
            if mode == 3 {
                assert!(events.is_empty());
                result.unwrap();
                continue;
            }
            assert_eq!(events, [Input::Down(KEY), Input::Up(KEY)]);
            if mode == 0 {
                result.unwrap();
            } else {
                assert!(result.is_err());
            }
        }
    }
}
