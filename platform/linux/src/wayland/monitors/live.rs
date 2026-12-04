//! Bagian wayland-client untuk monitors.rs (hanya linux).

use super::{assemble, output_id, OutputState, Shared};
use std::io;
use std::sync::Arc;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::{self, ZxdgOutputV1};

struct Out {
    /// Nama global di registry (kunci untuk global_remove).
    global: u32,
    wl: WlOutput,
    xdg: Option<ZxdgOutputV1>,
    st: OutputState,
}

struct App {
    outs: Vec<Out>,
    mgr: Option<ZxdgOutputManagerV1>,
    shared: Arc<Shared>,
}

impl App {
    fn publish(&self) {
        let states: Vec<OutputState> = self.outs.iter().map(|o| o.st.clone()).collect();
        self.shared.publish(assemble(&states));
    }

    fn add(&mut self, reg: &WlRegistry, qh: &QueueHandle<App>, global: u32, version: u32) {
        let wl = reg.bind::<WlOutput, _, _>(global, version.min(4), qh, global);
        let xdg = self.mgr.as_ref().map(|m| m.get_xdg_output(&wl, qh, global));
        self.outs.push(Out {
            global,
            wl,
            xdg,
            st: OutputState::default(),
        });
    }

    fn out_mut(&mut self, global: u32) -> Option<&mut Out> {
        self.outs.iter_mut().find(|o| o.global == global)
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for App {
    fn event(
        state: &mut Self,
        reg: &WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == "wl_output" => {
                state.add(reg, qh, name, version);
            }
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(i) = state.outs.iter().position(|o| o.global == name) {
                    let o = state.outs.remove(i);
                    if let Some(x) = o.xdg {
                        x.destroy();
                    }
                    if o.wl.version() >= 3 {
                        o.wl.release();
                    }
                    state.publish();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, u32> for App {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        g: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.out_mut(*g) else { return };
        match event {
            wl_output::Event::Geometry {
                x,
                y,
                make,
                model,
                transform,
                ..
            } => {
                o.st.geo_pos = (x, y);
                o.st.make = make;
                o.st.model = model;
                o.st.rotated = matches!(transform, WEnum::Value(t) if (t as u32) & 1 == 1);
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                if matches!(flags, WEnum::Value(f) if f.contains(wl_output::Mode::Current)) {
                    o.st.mode = Some((width, height));
                }
            }
            wl_output::Event::Scale { factor } => o.st.scale = factor,
            wl_output::Event::Name { name } => o.st.name = Some(name),
            wl_output::Event::Done => {
                o.st.ready = true;
                if o.st.name.is_none() {
                    let pos = o.st.logical_pos.unwrap_or(o.st.geo_pos);
                    eprintln!(
                        "Wayland monitors: unnamed output, using fallback ID {:?} (unstable, T-11)",
                        output_id(&o.st, pos).0
                    );
                }
                state.publish();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputV1, u32> for App {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        g: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.out_mut(*g) else { return };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => o.st.logical_pos = Some((x, y)),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                o.st.logical_size = Some((width, height))
            }
            // wl_output v4 `name` lebih diutamakan; xdg_output hanya mengisi bila kosong.
            zxdg_output_v1::Event::Name { name } => {
                o.st.name.get_or_insert(name);
            }
            // v3+: tidak ada `done`; wl_output.done yang mengakhiri satu perubahan atomik.
            zxdg_output_v1::Event::Done if o.xdg.as_ref().is_some_and(|x| x.version() < 3) => {
                o.st.ready = true;
                state.publish();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputManagerV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &ZxdgOutputManagerV1,
        _: <ZxdgOutputManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

fn other<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::other(format!("wayland monitors: {e}"))
}

/// Sambung, kumpulkan keadaan awal (dua roundtrip), lalu serahkan antrean ke utas pemantau.
pub(super) fn start(shared: Arc<Shared>) -> io::Result<()> {
    let conn = Connection::connect_to_env().map_err(|e| {
        io::Error::new(
            io::ErrorKind::NotConnected,
            format!("wayland monitors: {e}"),
        )
    })?;
    let (globals, mut queue) = registry_queue_init::<App>(&conn).map_err(other)?;
    let qh = queue.handle();
    let mgr = globals
        .bind::<ZxdgOutputManagerV1, _, _>(&qh, 1..=3, ())
        .ok();
    if mgr.is_none() {
        eprintln!("Wayland monitors: zxdg_output_manager_v1 is unavailable, falling back to wl_output geometry");
    }
    let mut app = App {
        outs: Vec::new(),
        mgr,
        shared,
    };
    let initial: Vec<(u32, u32)> = globals.contents().with_list(|l| {
        l.iter()
            .filter(|g| g.interface == "wl_output")
            .map(|g| (g.name, g.version))
            .collect()
    });
    for (name, version) in initial {
        app.add(globals.registry(), &qh, name, version);
    }
    queue.roundtrip(&mut app).map_err(other)?;
    queue.roundtrip(&mut app).map_err(other)?;
    std::thread::Builder::new()
        .name("wl-monitors".into())
        .spawn(move || {
            let _conn = conn; // jaga koneksi tetap hidup
            while queue.blocking_dispatch(&mut app).is_ok() {}
            eprintln!(
                "Wayland monitors: the connection closed, so the snapshot is no longer updated"
            );
        })?;
    Ok(())
}
