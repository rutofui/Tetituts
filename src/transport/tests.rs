use super::*;
use rcgen::{generate_simple_self_signed, CertifiedKey, KeyPair};
use rustls::pki_types::PrivatePkcs8KeyDer;
use std::net::{SocketAddr, TcpListener};
use std::thread;

const TIMEOUT: Duration = Duration::from_secs(5);
const NAME: &str = "tetituts.local";
const OFFER: [u8; 16] = [7; 16];

fn certificate() -> CertifiedKey<KeyPair> {
    generate_simple_self_signed(vec![NAME.into()]).unwrap()
}

fn credentials(own: &CertifiedKey<KeyPair>, peer: &CertifiedKey<KeyPair>) -> Credentials {
    Credentials {
        certificate: own.cert.der().clone(),
        key: PrivatePkcs8KeyDer::from(own.signing_key.serialize_der()).into(),
        peer: peer.cert.der().clone(),
    }
}

fn connect(credentials: &Credentials, address: SocketAddr, channel: Channel) -> Connection {
    credentials
        .connect(
            TcpStream::connect_timeout(&address, TIMEOUT).unwrap(),
            ServerName::try_from(NAME).unwrap(),
            channel,
            TIMEOUT,
        )
        .unwrap()
}

#[test]
fn one_listener_negotiates_both_channels_and_exchanges_frames() {
    let client_cert = certificate();
    let server_cert = certificate();
    let client = credentials(&client_cert, &server_cert);
    let server = credentials(&server_cert, &client_cert);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let mut control = server
            .accept(listener.accept().unwrap().0, TIMEOUT)
            .unwrap();
        assert_eq!(control.channel(), Channel::Control);
        assert_eq!(control.read_frame().unwrap(), b"offer");
        control.write_frame(b"accepted").unwrap();

        let mut data = server
            .accept(listener.accept().unwrap().0, TIMEOUT)
            .unwrap();
        assert_eq!(data.channel(), Channel::Data);
        assert_eq!(
            data.read_frame().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        let (_owner, binding) = session(&control, 1);
        let offer = data.read_data_offer().unwrap();
        assert_eq!(offer, OFFER);
        data.bind_data_with(&binding, offer).unwrap();
        assert_eq!(data.read_frame().unwrap(), b"request");
        data.write_frame(b"reply").unwrap();
    });
    let mut control = connect(&client, address, Channel::Control);
    control.write_frame(b"offer").unwrap();
    assert_eq!(control.read_frame().unwrap(), b"accepted");
    let mut data = connect(&client, address, Channel::Data);
    assert_eq!(
        data.write_frame(b"unbound").unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    let (owner, binding) = session(&control, 1);
    data.send_data_offer(OFFER).unwrap();
    data.bind_data_with(&binding, OFFER).unwrap();
    data.write_frame(b"request").unwrap();
    assert_eq!(data.read_frame().unwrap(), b"reply");
    drop(owner);
    assert_eq!(
        data.write_frame(b"late").unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    handle.join().unwrap();
}

struct Rig {
    client: Credentials,
    server: Credentials,
    listener: TcpListener,
    address: SocketAddr,
}

fn rig() -> Rig {
    let client_cert = certificate();
    let server_cert = certificate();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    Rig {
        client: credentials(&client_cert, &server_cert),
        server: credentials(&server_cert, &client_cert),
        address: listener.local_addr().unwrap(),
        listener,
    }
}

fn accept(server: &Credentials, listener: &TcpListener) -> Connection {
    server
        .accept(listener.accept().unwrap().0, TIMEOUT)
        .unwrap()
}

fn session(connection: &Connection, generation: u64) -> (Arc<()>, ControlBinding) {
    let owner = Arc::new(());
    let binding = connection
        .control_binding(Arc::downgrade(&owner), generation)
        .unwrap();
    (owner, binding)
}

#[test]
fn control_binding_secret_matches_and_is_control_only() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let handle = thread::spawn(move || {
        let control = accept(&server, &listener);
        let data = accept(&server, &listener);
        let (_owner, binding) = session(&control, 3);
        (
            *binding.secret(),
            binding.peer(),
            control.exporter(b"label", b"ctx").unwrap(),
            data.control_binding(Weak::new(), 1).is_err(),
        )
    });
    let control = connect(&client, address, Channel::Control);
    let data = connect(&client, address, Channel::Data);
    let (_owner, binding) = session(&control, 3);
    assert!(data.control_binding(Weak::new(), 1).is_err());
    let (secret, server_peer, exported, data_refused) = handle.join().unwrap();
    assert!(data_refused);
    assert_eq!(&secret, binding.secret());
    assert_eq!(binding.generation(), 3);
    assert_eq!(exported, control.exporter(b"label", b"ctx").unwrap());
    assert_ne!(exported, control.exporter(b"label", b"other").unwrap());
    // Each side's peer is the other certificate.
    assert_ne!(server_peer, binding.peer());
}

#[test]
fn two_data_connections_arrive_reversed_and_bind_to_their_own_offers() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let (first, second) = ([1u8; 16], [2u8; 16]);
    let handle = thread::spawn(move || {
        let control = accept(&server, &listener);
        let (_owner, binding) = session(&control, 1);
        let mut seen = Vec::new();
        for _ in 0..2 {
            let mut data = accept(&server, &listener);
            let offer = data.read_data_offer().unwrap();
            data.bind_data_with(&binding, offer).unwrap();
            assert_eq!(data.read_frame().unwrap(), offer);
            data.write_frame(&offer).unwrap();
            seen.push(offer);
        }
        seen
    });
    let control = connect(&client, address, Channel::Control);
    let (_owner, binding) = session(&control, 1);
    for offer in [second, first] {
        let mut data = connect(&client, address, Channel::Data);
        data.send_data_offer(offer).unwrap();
        data.bind_data_with(&binding, offer).unwrap();
        data.write_frame(&offer).unwrap();
        assert_eq!(data.read_frame().unwrap(), offer);
    }
    assert_eq!(handle.join().unwrap(), vec![second, first]);
}

#[test]
fn wrong_offer_or_foreign_session_proof_is_rejected() {
    // (client binding, server binding, client bind offer)
    for (client_index, server_index, client_offer) in [(0, 0, [9u8; 16]), (1, 0, OFFER)] {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let other = accept(&server, &listener);
            let (_o1, binding) = session(&control, 1);
            let (_o2, other_binding) = session(&other, 2);
            let bindings = [binding, other_binding];
            let mut data = accept(&server, &listener);
            let offer = data.read_data_offer().unwrap();
            assert_eq!(offer, OFFER);
            assert!(data.bind_data_with(&bindings[server_index], offer).is_err());
            assert_eq!(
                data.read_frame().unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
        });
        let control = connect(&client, address, Channel::Control);
        let other = connect(&client, address, Channel::Control);
        let (_o1, binding) = session(&control, 1);
        let (_o2, other_binding) = session(&other, 2);
        let bindings = [binding, other_binding];
        let mut data = connect(&client, address, Channel::Data);
        data.send_data_offer(OFFER).unwrap();
        assert!(data
            .bind_data_with(&bindings[client_index], client_offer)
            .is_err());
        assert_eq!(
            data.write_frame(b"replay").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        handle.join().unwrap();
    }
}

#[test]
fn binding_without_opener_is_rejected() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let handle = thread::spawn(move || {
        let control = accept(&server, &listener);
        let _session = session(&control, 1);
        let mut data = accept(&server, &listener);
        assert!(data.read_data_offer().is_err());
    });
    let control = connect(&client, address, Channel::Control);
    let (_owner, binding) = session(&control, 1);
    let mut data = connect(&client, address, Channel::Data);
    assert!(data.bind_data_with(&binding, OFFER).is_err());
    handle.join().unwrap();
}

#[test]
fn data_opener_is_accepted_only_once() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let handle = thread::spawn(move || {
        let control = accept(&server, &listener);
        let (_owner, binding) = session(&control, 1);
        let mut data = accept(&server, &listener);
        assert!(
            data.send_data_offer(OFFER).is_err(),
            "acceptor does not send"
        );
        assert_eq!(data.read_data_offer().unwrap(), OFFER);
        assert!(data.read_data_offer().is_err());
        assert_eq!(
            data.read_frame().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        data.bind_data_with(&binding, OFFER).unwrap();
        assert_eq!(data.read_frame().unwrap(), b"ok");
    });
    let control = connect(&client, address, Channel::Control);
    let (_owner, binding) = session(&control, 1);
    let mut data = connect(&client, address, Channel::Data);
    assert!(data.read_data_offer().is_err(), "dialer does not read");
    data.send_data_offer(OFFER).unwrap();
    assert!(data.send_data_offer(OFFER).is_err());
    assert_eq!(
        data.write_frame(b"early").unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    // The refused second opener leaves the connection usable.
    data.bind_data_with(&binding, OFFER).unwrap();
    data.write_frame(b"ok").unwrap();
    handle.join().unwrap();
    // Control connections carry no opener at all.
    let mut control = control;
    assert!(control.send_data_offer(OFFER).is_err());
    assert!(control.read_data_offer().is_err());
}

#[test]
fn data_io_dies_with_session_token_and_stale_bindings_stay_dead_after_reconnect() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let (offer_two, offer_three) = ([2u8; 16], [3u8; 16]);
    let handle = thread::spawn(move || {
        let control = accept(&server, &listener);
        let (owner, stale) = session(&control, 1);
        let mut data = accept(&server, &listener);
        let offer = data.read_data_offer().unwrap();
        data.bind_data_with(&stale, offer).unwrap();
        assert_eq!(data.read_frame().unwrap(), b"ping");
        data.write_frame(b"pong").unwrap();
        drop(owner);
        assert_eq!(
            data.read_frame().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        let mut late = accept(&server, &listener);
        let offer = late.read_data_offer().unwrap();
        assert!(late.bind_data_with(&stale, offer).is_err());

        let control = accept(&server, &listener);
        let (_owner, fresh) = session(&control, 2);
        let mut data = accept(&server, &listener);
        let offer = data.read_data_offer().unwrap();
        data.bind_data_with(&fresh, offer).unwrap();
        assert_eq!(data.read_frame().unwrap(), b"again");
    });
    let control = connect(&client, address, Channel::Control);
    let (owner, stale) = session(&control, 1);
    let worker_copy = stale.clone();
    let mut data = connect(&client, address, Channel::Data);
    data.send_data_offer(OFFER).unwrap();
    data.bind_data_with(&stale, OFFER).unwrap();
    data.write_frame(b"ping").unwrap();
    assert_eq!(data.read_frame().unwrap(), b"pong");
    drop(owner);
    assert!(!worker_copy.is_alive());
    assert_eq!(
        data.write_frame(b"late").unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    let mut late = connect(&client, address, Channel::Data);
    late.send_data_offer(offer_two).unwrap();
    assert!(late.bind_data_with(&worker_copy, offer_two).is_err());

    // Same peer reconnects: new control connection, new token.
    let control = connect(&client, address, Channel::Control);
    let (_owner, fresh) = session(&control, 2);
    assert_eq!(fresh.peer(), worker_copy.peer());
    assert!(fresh.is_alive());
    assert!(!worker_copy.is_alive());
    let mut data = connect(&client, address, Channel::Data);
    data.send_data_offer(offer_three).unwrap();
    data.bind_data_with(&fresh, offer_three).unwrap();
    data.write_frame(b"again").unwrap();
    handle.join().unwrap();
}

/// Client proof for `offer`, same formula as `exchange_binding_with`.
fn client_proof(data: &Connection, binding: &ControlBinding, offer: OfferId) -> Vec<u8> {
    let context = data.exporter(b"EXPORTER-Tetituts-Data-v1", &offer).unwrap();
    let key = hmac::Key::new(hmac::HMAC_SHA256, binding.secret());
    let mut input = Vec::new();
    input.extend_from_slice(DATA_BIND_CONTEXT);
    input.extend_from_slice(&context);
    input.extend_from_slice(b"client");
    hmac::sign(&key, &input).as_ref().to_vec()
}

#[test]
fn second_opener_frame_on_the_wire_fails_server_binding() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let handle = thread::spawn(move || {
        let control = accept(&server, &listener);
        let (_owner, binding) = session(&control, 1);
        let mut data = accept(&server, &listener);
        let offer = data.read_data_offer().unwrap();
        assert!(data.bind_data_with(&binding, offer).is_err());
        assert_eq!(
            data.read_frame().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(
            data.write_frame(b"x").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    });
    let control = connect(&client, address, Channel::Control);
    let (_owner, binding) = session(&control, 1);
    let mut data = connect(&client, address, Channel::Data);
    data.send_data_offer(OFFER).unwrap();
    // A malicious peer repeats the opener frame instead of a proof.
    data.write_raw(&OFFER).unwrap();
    let _ = data.bind_data_with(&binding, OFFER);
    handle.join().unwrap();
}

#[test]
fn proof_computed_for_another_offer_is_rejected_by_the_server_hmac() {
    let (x, y) = (OFFER, [8u8; 16]);
    // Control case (proof for the opener's offer) must succeed, which also
    // validates the helper; the Y proof must fail in the HMAC comparison.
    for (proof_offer, accepted) in [(x, true), (y, false)] {
        let Rig {
            client,
            server,
            listener,
            address,
        } = rig();
        let handle = thread::spawn(move || {
            let control = accept(&server, &listener);
            let (_owner, binding) = session(&control, 1);
            let mut data = accept(&server, &listener);
            let offer = data.read_data_offer().unwrap();
            assert_eq!(offer, x);
            let result = data.bind_data_with(&binding, offer);
            if accepted {
                result.unwrap();
                data.write_frame(b"ok").unwrap();
            } else {
                let error = result.unwrap_err().to_string();
                assert!(error.contains("did not match"), "{error}");
                assert_eq!(
                    data.read_frame().unwrap_err().kind(),
                    io::ErrorKind::BrokenPipe
                );
            }
        });
        let control = connect(&client, address, Channel::Control);
        let (_owner, binding) = session(&control, 1);
        let mut data = connect(&client, address, Channel::Data);
        data.send_data_offer(x).unwrap();
        let proof = client_proof(&data, &binding, proof_offer);
        data.write_raw(&proof).unwrap();
        let _ = data.read_raw();
        if accepted {
            assert_eq!(data.read_raw().unwrap(), b"ok");
        }
        handle.join().unwrap();
    }
}

#[test]
fn set_io_timeout_rejects_zero_and_replaces_the_deadline_per_frame() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let handle = thread::spawn(move || {
        let control = accept(&server, &listener);
        let (_owner, binding) = session(&control, 1);
        let mut data = accept(&server, &listener);
        let offer = data.read_data_offer().unwrap();
        data.bind_data_with(&binding, offer).unwrap();
        thread::sleep(Duration::from_millis(600));
        data.write_frame(b"late").unwrap();
        // Held open until the client is done.
        let _ = data.read_frame();
    });
    let control = connect(&client, address, Channel::Control);
    let (_owner, binding) = session(&control, 1);
    let mut data = connect(&client, address, Channel::Data);
    // Unbound data connection: the D-06 setup budget cannot be extended.
    assert_eq!(
        data.set_io_timeout(Duration::from_secs(30))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    data.send_data_offer(OFFER).unwrap();
    assert_eq!(
        data.set_io_timeout(Duration::from_secs(30))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    data.bind_data_with(&binding, OFFER).unwrap();
    assert_eq!(
        data.set_io_timeout(Duration::ZERO).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    // The rejected zero left the connection usable; short, then longer.
    data.set_io_timeout(Duration::from_millis(300)).unwrap();
    data.set_io_timeout(Duration::from_secs(3)).unwrap();
    let started = Instant::now();
    assert_eq!(data.read_frame().unwrap(), b"late");
    assert!(started.elapsed() >= Duration::from_millis(400));
    // Shorter deadline applies to the next frame.
    data.set_io_timeout(Duration::from_millis(300)).unwrap();
    let started = Instant::now();
    let error = data.read_frame().unwrap_err();
    let waited = started.elapsed();
    // A socket read timeout surfaces as WouldBlock on Unix, TimedOut elsewhere.
    assert!(
        matches!(
            error.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        ),
        "{error:?}"
    );
    assert!(waited >= Duration::from_millis(250), "{waited:?}");
    assert!(waited < Duration::from_millis(1500), "{waited:?}");
    drop(data);
    handle.join().unwrap();
}

#[test]
fn rejects_unpaired_client() {
    let server = certificate();
    let trusted = certificate();
    let unpaired = certificate();
    let unpaired = credentials(&unpaired, &server);
    let server = credentials(&server, &trusted);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = TcpStream::connect_timeout(&listener.local_addr().unwrap(), TIMEOUT).unwrap();
    let handle = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        assert!(server.accept(socket, TIMEOUT).is_err());
    });
    if let Ok(mut connection) = unpaired.connect(
        socket,
        ServerName::try_from(NAME).unwrap(),
        Channel::Control,
        TIMEOUT,
    ) {
        assert!(connection.read_frame().is_err());
    }
    handle.join().unwrap();
}

#[test]
fn checks_frame_sizes_before_reading_payload() {
    for header in [0u32, MAX_FRAME_BYTES as u32 + 1] {
        assert_eq!(
            read_frame(&mut header.to_be_bytes().as_slice())
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
    assert_eq!(
        read_frame(&mut [0, 0, 0, 4, b'a', b'b', b'c'].as_slice())
            .unwrap_err()
            .kind(),
        io::ErrorKind::UnexpectedEof
    );
}

fn dial(
    credentials: &Credentials,
    address: SocketAddr,
    channel: Channel,
    timeout: Duration,
) -> Result<Connection> {
    credentials.connect(
        TcpStream::connect_timeout(&address, TIMEOUT).unwrap(),
        ServerName::try_from(NAME).unwrap(),
        channel,
        timeout,
    )
}

fn error_kind(error: &(dyn std::error::Error + Send + Sync + 'static)) -> io::ErrorKind {
    error
        .downcast_ref::<io::Error>()
        .map_or(io::ErrorKind::Other, io::Error::kind)
}

fn is_timeout(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::TimedOut
}

#[test]
fn channels_negotiate_the_proto_alpn_names() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let handle = thread::spawn(move || {
        let control = accept(&server, &listener);
        let data = accept(&server, &listener);
        (
            control.tls.alpn_protocol().map(<[u8]>::to_vec),
            data.tls.alpn_protocol().map(<[u8]>::to_vec),
        )
    });
    let control = connect(&client, address, Channel::Control);
    let data = connect(&client, address, Channel::Data);
    assert_eq!(control.tls.alpn_protocol(), Some(ALPN_CONTROL));
    assert_eq!(data.tls.alpn_protocol(), Some(ALPN_DATA));
    let (server_control, server_data) = handle.join().unwrap();
    assert_eq!(server_control.as_deref(), Some(ALPN_CONTROL));
    assert_eq!(server_data.as_deref(), Some(ALPN_DATA));
    assert_eq!(ALPN_CONTROL, b"tetituts/control/2");
    for channel in [Channel::Control, Channel::Data, Channel::Pair] {
        assert_eq!(
            Channel::from_protocol(Some(channel.protocol())).unwrap(),
            channel
        );
    }
    assert!(Channel::from_protocol(Some(b"tetituts/control/1")).is_err());
    assert!(Channel::from_protocol(None).is_err());
}

#[test]
fn acceptor_setup_budget_is_one_absolute_deadline_not_per_frame() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let step = Duration::from_millis(450);
    let setup = Duration::from_secs(1);
    // Hostile data dialer: handshake, then opener, proof and a late reply,
    // each step slower than nothing but below the timeout (3 x 0.45 s).
    let handle = thread::spawn(move || {
        let _control = dial(&client, address, Channel::Control, TIMEOUT).unwrap();
        let mut data = dial(&client, address, Channel::Data, TIMEOUT).unwrap();
        thread::sleep(step);
        data.send_data_offer(OFFER).unwrap();
        thread::sleep(step);
        thread::sleep(step);
        let _ = data.write_raw(&[0u8; 32]);
        thread::sleep(Duration::from_millis(300));
    });
    let control = accept(&server, &listener);
    let (_owner, binding) = session(&control, 1);
    let (socket, _) = listener.accept().unwrap();
    let started = Instant::now();
    let mut data = server.accept(socket, setup).unwrap();
    let offer = data.read_data_offer().unwrap();
    let error = data.bind_data_with(&binding, offer).unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(
        error_kind(error.as_ref()),
        io::ErrorKind::TimedOut,
        "{error}"
    );
    assert!(elapsed >= Duration::from_millis(900), "{elapsed:?}");
    assert!(elapsed < Duration::from_millis(2500), "{elapsed:?}");
    handle.join().unwrap();
}

#[test]
fn dialer_setup_budget_is_one_absolute_deadline_from_connect() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let setup = Duration::from_secs(1);
    let handle = thread::spawn(move || {
        let control = accept(&server, &listener);
        let (_owner, binding) = session(&control, 1);
        let (socket, _) = listener.accept().unwrap();
        // Slow acceptor: handshake at ~0.6 s, proof only at ~1.2 s.
        thread::sleep(Duration::from_millis(600));
        let mut data = server.accept(socket, TIMEOUT).unwrap();
        let offer = data.read_data_offer().unwrap();
        thread::sleep(Duration::from_millis(600));
        let _ = data.bind_data_with(&binding, offer);
    });
    let control = connect(&client, address, Channel::Control);
    let (_owner, binding) = session(&control, 1);
    let started = Instant::now();
    let mut data = dial(&client, address, Channel::Data, setup).unwrap();
    data.send_data_offer(OFFER).unwrap();
    let error = data.bind_data_with(&binding, OFFER).unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(
        error_kind(error.as_ref()),
        io::ErrorKind::TimedOut,
        "{error}"
    );
    assert!(elapsed >= Duration::from_millis(900), "{elapsed:?}");
    assert!(elapsed < Duration::from_millis(2500), "{elapsed:?}");
    handle.join().unwrap();
}

#[test]
fn budget_survives_bind_with_until_set_io_timeout_then_restarts_per_frame() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let setup = Duration::from_secs(1);
    let gap = Duration::from_millis(1300);
    let handle = thread::spawn(move || {
        let control = accept(&server, &listener);
        let (_owner, binding) = session(&control, 1);
        // Connection 1: only the absolute budget applies. The frame arrives
        // ~0.7 s after binding, inside a restarted 1 s budget but after the
        // absolute one (started at dial, ~0.5 s spent before binding).
        let (socket, _) = listener.accept().unwrap();
        let mut data = server.accept(socket, TIMEOUT).unwrap();
        let offer = data.read_data_offer().unwrap();
        data.bind_data_with(&binding, offer).unwrap();
        thread::sleep(Duration::from_millis(700));
        let _ = data.write_frame(b"late");
        // Connection 2: per-frame after set_io_timeout.
        let (socket, _) = listener.accept().unwrap();
        let mut data = server.accept(socket, TIMEOUT).unwrap();
        let offer = data.read_data_offer().unwrap();
        data.bind_data_with(&binding, offer).unwrap();
        data.set_io_timeout(Duration::from_secs(5)).unwrap();
        thread::sleep(gap);
        data.write_frame(b"one").unwrap();
        thread::sleep(gap);
        data.write_frame(b"two").unwrap();
        let _ = data.read_frame();
    });
    let control = connect(&client, address, Channel::Control);
    let (_owner, binding) = session(&control, 1);

    let mut data = dial(&client, address, Channel::Data, setup).unwrap();
    data.send_data_offer(OFFER).unwrap();
    thread::sleep(Duration::from_millis(500));
    data.bind_data_with(&binding, OFFER).unwrap();
    let started = Instant::now();
    // A per-frame restart after `bind_data_with` would give a fresh 1 s and
    // receive "late" (~0.7 s): only the absolute deadline makes this time out.
    let error = data
        .read_frame()
        .expect_err("bind_data_with must not restart the setup budget");
    let elapsed = started.elapsed();
    assert!(is_timeout(&error), "{error:?}");
    assert!(elapsed < Duration::from_millis(600), "{elapsed:?}");

    let mut data = dial(&client, address, Channel::Data, setup).unwrap();
    data.send_data_offer([5; 16]).unwrap();
    data.bind_data_with(&binding, [5; 16]).unwrap();
    data.set_io_timeout(Duration::from_millis(2000)).unwrap();
    let started = Instant::now();
    assert_eq!(data.read_frame().unwrap(), b"one");
    assert!(started.elapsed() >= Duration::from_millis(1000));
    // 2.6 s since the first frame's start exceeds 2 s: only per-frame restart passes.
    assert_eq!(data.read_frame().unwrap(), b"two");
    assert!(started.elapsed() >= Duration::from_millis(2400));
    drop(data);
    handle.join().unwrap();
}

#[test]
fn control_deadline_restarts_per_frame() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let timeout = Duration::from_secs(1);
    let handle = thread::spawn(move || {
        let mut control = server
            .accept(listener.accept().unwrap().0, timeout)
            .unwrap();
        control.write_frame(b"a").unwrap();
        control.write_frame(b"b").unwrap();
        thread::sleep(Duration::from_millis(3500));
    });
    let mut control = dial(&client, address, Channel::Control, timeout).unwrap();
    assert_eq!(control.read_frame().unwrap(), b"a");
    thread::sleep(Duration::from_millis(1300));
    assert_eq!(control.read_frame().unwrap(), b"b");
    // Waiting inside one frame still ends at the per-frame timeout.
    let started = Instant::now();
    let error = control.read_frame().unwrap_err();
    assert!(is_timeout(&error), "{error:?}");
    assert!(started.elapsed() >= Duration::from_millis(900));
    drop(control);
    handle.join().unwrap();
}

#[test]
fn into_nonblocking_moves_the_session_token_and_refuses_data() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let client_fingerprint = fingerprint(&client.certificate);
    let server_fingerprint = fingerprint(&server.certificate);
    let handle = thread::spawn(move || {
        let first = accept(&server, &listener);
        let second = accept(&server, &listener);
        let data = accept(&server, &listener);
        let first = first.into_nonblocking().unwrap();
        let second = second.into_nonblocking().unwrap();
        assert!(matches!(first.io, NbIo::Tcp(_)));
        assert_eq!(first.peer, client_fingerprint);
        assert_eq!(first.binding.peer(), client_fingerprint);
        (
            first,
            second,
            data.into_nonblocking().err().map(|e| e.kind()),
        )
    });
    let control = connect(&client, address, Channel::Control);
    let _second = connect(&client, address, Channel::Control);
    let _data = connect(&client, address, Channel::Data);
    let (first, second, refused) = handle.join().unwrap();
    assert_eq!(refused, Some(io::ErrorKind::InvalidInput));
    assert_eq!(first.binding.peer(), client_fingerprint);
    assert_eq!(control.peer_device().unwrap(), server_fingerprint);
    let local = control.control_binding(Weak::new(), 1).unwrap();
    assert_eq!(local.secret(), first.binding.secret());
    assert_ne!(first.binding.secret(), second.binding.secret());
    assert!(first.binding.generation() >= 1);
    assert!(second.binding.generation() > first.binding.generation());
    assert!(first.binding.is_alive());
    let watcher = first.binding.clone();
    let NbConnection { lifetime, .. } = first;
    assert!(watcher.is_alive());
    drop(lifetime);
    assert!(!watcher.is_alive());
    assert!(second.binding.is_alive());
}

#[test]
fn close_gracefully_is_bounded_and_ends_with_eof_for_the_peer() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let peer = TcpStream::connect_timeout(&address, TIMEOUT).unwrap();
    let (socket, _) = listener.accept().unwrap();
    let mut io = Io::new(Stream::Tcp(socket), TIMEOUT).unwrap();
    // Silent peer: drain stops at ~250 ms, far below the setup budget.
    let started = Instant::now();
    io.close_gracefully();
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(200), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
    let mut peer = peer;
    peer.set_read_timeout(Some(TIMEOUT)).unwrap();
    assert_eq!(peer.read(&mut [0u8; 8]).unwrap(), 0);
}

fn poll_until(connection: &mut Connection) -> io::Result<Vec<u8>> {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(frame) = connection.poll_frame(Duration::from_millis(20))? {
            return Ok(frame);
        }
        assert!(Instant::now() < end, "frame tidak datang");
    }
}

/// Write raw partial frame bytes over TLS without a frame wrapper.
fn write_plain(connection: &mut Connection, bytes: &[u8]) {
    let Connection { tls, io, .. } = connection;
    let result = match tls {
        rustls::Connection::Client(tls) => {
            let mut stream = rustls::Stream::new(tls, io);
            stream.write_all(bytes).and_then(|()| stream.flush())
        }
        rustls::Connection::Server(tls) => {
            let mut stream = rustls::Stream::new(tls, io);
            stream.write_all(bytes).and_then(|()| stream.flush())
        }
    };
    result.unwrap();
}

#[test]
fn poll_frame_without_data_returns_none_and_keeps_the_connection_open() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let handle = thread::spawn(move || {
        let mut control = accept(&server, &listener);
        wait.recv().unwrap();
        control.write_frame(b"late").unwrap();
        control.write_frame(b"next").unwrap();
    });
    let mut control = connect(&client, address, Channel::Control);
    for _ in 0..3 {
        assert_eq!(control.poll_frame(Duration::from_millis(30)).unwrap(), None);
    }
    go.send(()).unwrap();
    assert_eq!(poll_until(&mut control).unwrap(), b"late");
    // The connection stays open and regular blocking reads still work.
    assert_eq!(control.read_frame().unwrap(), b"next");
    handle.join().unwrap();
}

#[cfg(windows)]
#[test]
fn idle_polls_do_not_shorten_the_windows_receive_timeout_before_a_reply() {
    let (mut client, mut server) = crate::testkit::net::tcp_connection_pair().unwrap();
    fn socket(io: &Io) -> &TcpStream {
        let IoKind::Tcp(socket) = &io.kind else {
            unreachable!()
        };
        socket
    }
    // As with a pairing dialog, the peer is waiting for our decision.
    // There must be no timed recv on an idle socket between polls.
    socket(&client.io).set_read_timeout(Some(TIMEOUT)).unwrap();
    for _ in 0..3 {
        assert_eq!(client.poll_frame(Duration::from_millis(25)).unwrap(), None);
        assert_eq!(socket(&client.io).read_timeout().unwrap(), Some(TIMEOUT));
    }
    write_plain(&mut server, &[0, 0]);
    assert_eq!(client.poll_frame(Duration::from_millis(50)).unwrap(), None);
    client.write_frame(b"decision").unwrap();
    assert_eq!(server.read_frame().unwrap(), b"decision");
    write_plain(&mut server, &[0, 1, b'x']);
    assert_eq!(client.read_frame().unwrap(), b"x");
}

#[test]
fn into_nonblocking_refuses_to_drop_partial_bytes() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let (sent, sent_rx) = std::sync::mpsc::channel::<()>();
    let handle = thread::spawn(move || {
        let mut control = accept(&server, &listener);
        write_plain(&mut control, &[0, 0, 0, 5, b'a']);
        sent.send(()).unwrap();
        thread::sleep(Duration::from_millis(300));
    });
    let mut control = connect(&client, address, Channel::Control);
    sent_rx.recv().unwrap();
    for _ in 0..3 {
        assert_eq!(control.poll_frame(Duration::from_millis(30)).unwrap(), None);
    }
    let error = control.into_nonblocking().err().expect("harus ditolak");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    handle.join().unwrap();
}

#[test]
fn poll_frame_keeps_partial_bytes_for_the_next_read() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let (sent, sent_rx) = std::sync::mpsc::channel::<()>();
    let (go, go_rx) = std::sync::mpsc::channel::<()>();
    let handle = thread::spawn(move || {
        let mut control = accept(&server, &listener);
        // Five header bytes and two payload bytes arrive first, followed by the rest.
        write_plain(&mut control, &[0, 0, 0, 5, b'a', b'b']);
        sent.send(()).unwrap();
        go_rx.recv().unwrap();
        write_plain(&mut control, b"cde");
        write_plain(&mut control, &[0, 0]);
        sent.send(()).unwrap();
        go_rx.recv().unwrap();
        write_plain(&mut control, &[0, 1, b'z']);
    });
    let mut control = connect(&client, address, Channel::Control);
    sent_rx.recv().unwrap();
    for _ in 0..3 {
        assert_eq!(control.poll_frame(Duration::from_millis(30)).unwrap(), None);
    }
    go.send(()).unwrap();
    assert_eq!(poll_until(&mut control).unwrap(), b"abcde");
    // A partial header (two of four bytes) also survives.
    sent_rx.recv().unwrap();
    assert_eq!(control.poll_frame(Duration::from_millis(30)).unwrap(), None);
    go.send(()).unwrap();
    // Resume with an ordinary blocking read.
    assert_eq!(control.read_frame().unwrap(), b"z");
    handle.join().unwrap();
}

#[test]
fn poll_frame_reports_eof_and_invalid_length_as_errors_and_closes() {
    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let handle = thread::spawn(move || {
        let control = accept(&server, &listener);
        drop(control);
    });
    let mut control = connect(&client, address, Channel::Control);
    handle.join().unwrap();
    let error = poll_until(&mut control).unwrap_err();
    assert_ne!(error.kind(), io::ErrorKind::TimedOut, "{error:?}");
    assert_eq!(
        control
            .poll_frame(Duration::from_millis(10))
            .unwrap_err()
            .kind(),
        io::ErrorKind::BrokenPipe,
        "koneksi gagal tertutup"
    );

    let Rig {
        client,
        server,
        listener,
        address,
    } = rig();
    let handle = thread::spawn(move || {
        let mut control = accept(&server, &listener);
        let too_big = (MAX_FRAME_BYTES as u32 + 1).to_be_bytes();
        write_plain(&mut control, &too_big);
        thread::sleep(Duration::from_millis(300));
    });
    let mut control = connect(&client, address, Channel::Control);
    let error = poll_until(&mut control).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    handle.join().unwrap();
}
