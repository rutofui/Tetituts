//! Real InputCapture requests on a private D-Bus broker. The mock rejects
//! stale zone IDs and updates to an already enabled session, like Mutter.
use super::*;
use crate::wayland::test_bus::{path, respond, Bus, Options, OWNER, ROOT};
use std::collections::HashMap;
use zbus::{
    message::Header,
    zvariant::{OwnedObjectPath, Value},
};

#[derive(Default)]
struct Capture {
    enabled: bool,
    zone_set: u32,
    reject: bool,
    calls: Vec<&'static str>,
}

struct Service(Arc<Mutex<Capture>>);

#[zbus::interface(name = "org.freedesktop.portal.InputCapture")]
impl Service {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }

    #[zbus(property)]
    fn supported_capabilities(&self) -> u32 {
        // GNOME 50 advertises an additional capability unknown to ashpd.
        0b1111
    }

    async fn create_session(
        &self,
        _parent: &str,
        options: Options,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> OwnedObjectPath {
        let session = path(&header, "session", &options["session_handle_token"]);
        respond(
            bus,
            &header,
            &options,
            HashMap::from([
                ("session_handle", Value::from(session)),
                ("capabilities", Value::from(3u32)),
            ]),
        )
        .await
    }

    async fn get_zones(
        &self,
        _session: OwnedObjectPath,
        options: Options,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> OwnedObjectPath {
        let id = {
            let mut state = self.0.lock().unwrap();
            state.calls.push("zones");
            state.zone_set += 1;
            state.zone_set
        };
        respond(
            bus,
            &header,
            &options,
            HashMap::from([("zone_set", Value::from(id))]),
        )
        .await
    }

    async fn set_pointer_barriers(
        &self,
        _session: OwnedObjectPath,
        options: Options,
        barriers: Vec<Options>,
        zone_set: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> OwnedObjectPath {
        let failed = {
            let mut state = self.0.lock().unwrap();
            state
                .calls
                .push(if barriers.is_empty() { "clear" } else { "set" });
            if !barriers.is_empty() && (state.enabled || state.zone_set != zone_set || state.reject)
            {
                vec![1u32]
            } else {
                vec![]
            }
        };
        respond(
            bus,
            &header,
            &options,
            HashMap::from([("failed_barriers", Value::from(failed))]),
        )
        .await
    }

    fn enable(&self, _session: OwnedObjectPath, _options: Options) {
        let mut state = self.0.lock().unwrap();
        state.calls.push("enable");
        state.enabled = true;
    }

    fn release(&self, _session: OwnedObjectPath, options: Options) {
        assert_eq!(u32::try_from(&options["activation_id"]).unwrap(), 17);
        assert!(!options.contains_key("cursor_position"));
        self.0.lock().unwrap().calls.push("release");
    }

    fn disable(&self, _session: OwnedObjectPath, _options: Options) {
        let mut state = self.0.lock().unwrap();
        state.calls.push("disable");
        state.enabled = false;
    }
}

#[test]
#[ignore = "requires dbus-daemon for an isolated session bus"]
fn private_portal_only_arms_complete_screen_edges_and_refreshes_zones() {
    let bus = Bus::new();
    let state = Arc::new(Mutex::new(Capture::default()));
    let _service = zbus::block_on(
        bus.connect()
            .name(OWNER)
            .unwrap()
            .serve_at(ROOT, Service(state.clone()))
            .unwrap()
            .build(),
    )
    .unwrap();
    let conn = zbus::block_on(bus.connect().build()).unwrap();
    let portal = zbus::block_on(InputCapture::with_connection(conn)).unwrap();
    assert!(zbus::block_on(supports_input(&portal)).unwrap());
    let (session, _) = zbus::block_on(portal.create_session(None, Default::default())).unwrap();
    let (tx, _rx) = std::sync::mpsc::sync_channel(8);
    let core = Mutex::new(Core::new(tx));
    let mut armed = None;
    let mut change = |barriers: &[Barrier]| {
        zbus::block_on(bounded(
            Duration::from_secs(5),
            replace_barriers(&portal, &session, &core, &mut armed, barriers),
        ))
    };
    let edge = |x| Barrier {
        id: 1,
        x1: x,
        y1: 0,
        x2: x,
        y2: 899,
    };
    let calls = || std::mem::take(&mut state.lock().unwrap().calls);
    change(&[edge(1440)]).unwrap();
    assert_eq!(calls(), ["zones", "set", "enable"]);
    change(&[edge(0)]).unwrap();
    assert_eq!(calls(), ["disable", "zones", "set", "enable"]);
    change(&[]).unwrap();
    assert_eq!(calls(), ["disable", "zones", "clear"]);
    assert!(!state.lock().unwrap().enabled);
    state.lock().unwrap().reject = true;
    assert_eq!(
        change(&[edge(1452)]).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(calls(), ["zones", "set", "clear"]);
    assert!(!state.lock().unwrap().enabled);
}

#[test]
#[ignore = "requires dbus-daemon for an isolated session bus"]
fn private_legacy_portal_retains_unaffected_edges_and_rejects_new_geometry() {
    let bus = Bus::new();
    let state = Arc::new(Mutex::new(Capture::default()));
    let _service = zbus::block_on(
        bus.connect()
            .name(OWNER)
            .unwrap()
            .serve_at(ROOT, Service(state.clone()))
            .unwrap()
            .build(),
    )
    .unwrap();
    let conn = zbus::block_on(bus.connect().build()).unwrap();
    let portal = zbus::block_on(InputCapture::with_connection(conn)).unwrap();
    let (session, _) = zbus::block_on(portal.create_session(None, Default::default())).unwrap();
    let (tx, _rx) = std::sync::mpsc::sync_channel(8);
    let core = Mutex::new(Core::new(tx));
    let mut armed = None;
    let mut change = |rev, barriers: &[Barrier]| {
        zbus::block_on(bounded(
            Duration::from_secs(5),
            update_barriers(&portal, &session, &core, &mut armed, true, rev, barriers),
        ))?;
        lock(&core).commit_barriers(rev, barriers);
        Ok::<_, io::Error>(())
    };
    let left = Barrier {
        id: 1,
        x1: 0,
        y1: 0,
        x2: 0,
        y2: 899,
    };
    let right = Barrier {
        id: 2,
        x1: 1440,
        x2: 1440,
        ..left
    };
    let calls = || std::mem::take(&mut state.lock().unwrap().calls);
    change(1, &[left, right]).unwrap();
    assert_eq!(calls(), ["zones", "set", "enable"]);
    let now = Instant::now();
    lock(&core).emulating(now, 17);
    assert_eq!(lock(&core).activated(now, Some(17), None, Some(2)), None);
    change(2, &[Barrier { id: 1, ..right }]).unwrap();
    assert_eq!(lock(&core).active().unwrap().barrier, 1);
    assert!(calls().is_empty());
    change(3, &[left]).unwrap();
    assert_eq!(calls(), ["release"]);
    assert!(lock(&core).active().is_none());
    change(4, &[]).unwrap();
    change(5, &[left, right]).unwrap();
    assert!(change(6, &[left, left]).is_err());
    assert!(change(
        7,
        &[Barrier {
            x1: 1600,
            x2: 1600,
            ..right
        }]
    )
    .is_err());
    assert!(calls().is_empty());
    assert!(state.lock().unwrap().enabled);
}
