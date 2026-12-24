use super::*;

const KEY: Control = Control::Key(4);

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
fn slow_grant_and_renewal_tolerate_high_rtt_while_local_control_has_a_shorter_failsafe() {
    let (lifetime, _, grant) = crate::proto::LEASE_SLOW_DEFAULT;
    let slow = (lifetime, crate::proto::LEASE_FAST_DEFAULT.1, grant);
    let mut owner = ControllerLease::new(slow).unwrap();
    let id = [7; 16];
    let mut now = Instant::now();
    owner.request(now, LeasePurpose::Focus);
    assert_eq!(owner.next_deadline(), Some(now + grant));
    now += grant - Duration::from_millis(1);
    assert_eq!(
        owner.on_frame(Frame::Grant { id }, now).events,
        [LeaseEvent::Granted { id }]
    );
    for seq in 0..100 {
        let nonce = [seq; 16];
        assert!(owner
            .on_frame(Frame::Challenge { id, nonce }, now)
            .events
            .is_empty());
        assert_eq!(
            owner.tick(now).send,
            [Outbound::Frame(Frame::Response { id, nonce })]
        );
        assert!(owner.is_active());
        if seq < 99 {
            now += Duration::from_millis(749);
        }
    }
    let timeout = now + Duration::from_millis(1100);
    assert_eq!(owner.next_deadline(), Some(timeout));
    assert!(owner
        .tick(timeout - Duration::from_millis(1))
        .events
        .is_empty());
    assert_eq!(
        owner.tick(timeout).events,
        [LeaseEvent::Expired(ExpireCause::Challenge)]
    );
    assert!(!owner.is_active());
    assert!(owner
        .on_frame(Frame::Challenge { id, nonce: id }, timeout)
        .send
        .is_empty());
}

#[test]
fn slow_suspension_before_a_scheduled_response_cannot_extend_capture_for_an_extra_heartbeat() {
    let slow = crate::proto::LEASE_SLOW_DEFAULT;
    let mut owner = ControllerLease::new(slow).unwrap();
    let id = [5; 16];
    let now = Instant::now();
    owner.request(now, LeasePurpose::Focus);
    owner.on_frame(Frame::Grant { id }, now);
    owner.on_frame(Frame::Challenge { id, nonce: [1; 16] }, now);
    owner.tick(now);
    let stopped = now + Duration::from_millis(1);
    owner.on_frame(Frame::Challenge { id, nonce: [2; 16] }, stopped);
    assert_eq!(owner.next_deadline(), Some(now + slow.1));
    owner.tick(now + slow.1);
    let deadline = owner.next_deadline().unwrap();
    assert!(deadline.duration_since(stopped) + slow.1 <= Duration::from_secs(2));
    assert_eq!(
        owner.tick(deadline).events,
        [LeaseEvent::Expired(ExpireCause::Challenge)]
    );
}
