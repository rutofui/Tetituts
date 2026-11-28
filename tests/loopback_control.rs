//! Exercise two authenticated endpoints without touching the desktop.

use rcgen::{generate_simple_self_signed, CertifiedKey, KeyPair};
use rustls::pki_types::{PrivatePkcs8KeyDer, ServerName};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};
use tetituts::lease::{Control, Input, Receiver};
use tetituts::pairing::{fingerprint, Pairing};
use tetituts::transport::{Channel, Credentials};

const NAME: &str = "tetituts.local";
const TIMEOUT: Duration = Duration::from_secs(5);
const LEASE: Duration = Duration::from_millis(500);
const MODIFIER: Control = Control::Key(0xe0);

fn credentials(own: &CertifiedKey<KeyPair>, peer: &CertifiedKey<KeyPair>) -> Credentials {
    let now = Instant::now();
    let mut pairing = Pairing::default();
    pairing.open(now);
    let prompt = pairing.offer(peer.cert.der().clone(), now).unwrap();
    // The test acts as the operator at both ends and compares with the peer's local cert.
    let verified = pairing
        .approve(&prompt, &fingerprint(peer.cert.der()), now)
        .unwrap();
    Credentials {
        certificate: own.cert.der().clone(),
        key: PrivatePkcs8KeyDer::from(own.signing_key.serialize_der()).into(),
        peer: verified,
    }
}

#[test]
fn two_authenticated_endpoints_discard_input_after_receiver_timeout() {
    let caller = generate_simple_self_signed(vec![NAME.into()]).unwrap();
    let target = generate_simple_self_signed(vec![NAME.into()]).unwrap();
    let client = credentials(&caller, &target);
    let server = credentials(&target, &caller);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();

    let target = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        let mut connection = server.accept(socket, TIMEOUT).unwrap();
        assert_eq!(connection.channel(), Channel::Control);

        // The fixture supplies the local user approval and a controlled clock.
        // The wire frames are test markers, not the production input protocol.
        let start = Instant::now();
        let mut receiver = Receiver::new(LEASE).unwrap();
        let grant = receiver.grant(1, start).unwrap();
        let mut delivered = Vec::new();
        connection.write_frame(b"locally-approved").unwrap();

        assert_eq!(connection.read_frame().unwrap(), b"press");
        assert!(receiver
            .input(grant, 1, Input::Down(MODIFIER), start, |input| {
                delivered.push(input);
                Ok::<(), ()>(())
            })
            .unwrap());
        connection.write_frame(b"press-applied").unwrap();

        let cleanup = receiver.expire(start + LEASE);
        delivered.extend(cleanup.into_iter().map(Input::Up));
        assert_eq!(connection.read_frame().unwrap(), b"queued-press");
        assert!(!receiver
            .input(grant, 2, Input::Down(MODIFIER), start + LEASE, |input| {
                delivered.push(input);
                Ok::<(), ()>(())
            },)
            .unwrap());
        assert_eq!(delivered, [Input::Down(MODIFIER), Input::Up(MODIFIER)]);
        connection.write_frame(b"expired-and-cleared").unwrap();
    });
    let stream = TcpStream::connect_timeout(&address, TIMEOUT).unwrap();
    let mut connection = client
        .connect(
            stream,
            ServerName::try_from(NAME).unwrap(),
            Channel::Control,
            TIMEOUT,
        )
        .unwrap();
    assert_eq!(connection.read_frame().unwrap(), b"locally-approved");
    connection.write_frame(b"press").unwrap();
    assert_eq!(connection.read_frame().unwrap(), b"press-applied");
    connection.write_frame(b"queued-press").unwrap();
    assert_eq!(connection.read_frame().unwrap(), b"expired-and-cleared");
    target.join().unwrap();
}
