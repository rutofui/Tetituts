//! Bridge a native file drag and a remote file-only pointer. Only the
//! receiving file manager resolves a folder. No payload is sent until Placed.
#[cfg(target_os = "macos")]
use platform_macos::{
    edge_drop::{Gesture, Phase},
    folder_drop::Preview,
};
#[cfg(windows)]
use platform_windows::{
    edge_drop::{Gesture, Phase},
    folder_drop::Preview,
};
use std::{
    io,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use tetituts::{
    engine::api::{
        DragNotice, EngineCommand, EngineHandle, FileEdge, FOLDER_DROP_WAIT, FOLDER_PREVIEW_IDLE,
    },
    layout_doc::SideName,
    proto::{FolderGesture as G, OfferId},
};

const TICK: Duration = Duration::from_millis(16);
pub(super) const NO_MOVEMENT: &str =
    "Keep holding the mouse button and move + Copy into the receiving folder before releasing.";
pub(super) const INVALID_FOLDER: &str =
    "Drop on empty space inside a local Finder or Explorer folder. On Mac, check Accessibility.";

fn same(a: &DragNotice, b: &DragNotice) -> bool {
    a.peer == b.peer && a.session == b.session && a.offer == b.offer
}

pub(super) fn listen(
    engine: EngineHandle,
    notices: Receiver<DragNotice>,
) -> io::Result<Receiver<DragNotice>> {
    let (tx, rx) = mpsc::sync_channel(16);
    thread::Builder::new()
        .name("tetituts-folder-drop".into())
        .spawn(move || {
            let mut visible: Option<(DragNotice, Preview, Instant)> = None;
            loop {
                let n = if let Some((_, _, seen)) = &visible {
                    Preview::pump();
                    if seen.elapsed() >= FOLDER_PREVIEW_IDLE {
                        visible = None;
                        continue;
                    }
                    match notices.recv_timeout(TICK) {
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                        Ok(n) => n,
                    }
                } else {
                    match notices.recv() {
                        Ok(n) => n,
                        Err(_) => break,
                    }
                };
                match &n.event {
                    G::Placed | G::Rejected => {
                        let _ = tx.try_send(n);
                    }
                    G::Enter {
                        monitor,
                        count,
                        x,
                        y,
                    } => {
                        drop(visible.take());
                        if let Some(p) = Preview::new(monitor, *count) {
                            p.show(*x, *y);
                            visible = Some((n, p, Instant::now()));
                        } else {
                            let _ = engine.call(EngineCommand::AnswerGesture {
                                notice: Box::new(n),
                                folder: None,
                            });
                        }
                    }
                    _ if !visible
                        .as_ref()
                        .is_some_and(|(active, ..)| same(active, &n)) => {}
                    G::Move { x, y } => {
                        if let Some((_, p, seen)) = visible.as_mut() {
                            p.show(*x, *y);
                            *seen = Instant::now();
                        }
                    }
                    G::Release { x, y } => {
                        if let Some((_, p, _)) = visible.take() {
                            let folder = p.release(*x, *y);
                            let _ = engine.call(EngineCommand::AnswerGesture {
                                notice: Box::new(n),
                                folder,
                            });
                        }
                    }
                    G::Cancel => visible = None,
                }
            }
        })?;
    Ok(rx)
}

struct Pointer {
    x: i64,
    y: i64,
    max_x: i64,
    max_y: i64,
}
impl Pointer {
    fn new(side: SideName, size: (u32, u32), offset: i64, span: u32, along: u16) -> Self {
        // The shared segment is half-open. Round the source's normalized
        // offset back to a pixel, keeping the last pixel inside the segment.
        let pixel = (i64::from(span) * i64::from(along) + 32767) / 65535;
        let pos = offset + pixel.min(i64::from(span.saturating_sub(1)));
        let (max_x, max_y) = (
            i64::from(size.0.saturating_sub(1)),
            i64::from(size.1.saturating_sub(1)),
        );
        // The copy badge extends right and down from its hot spot. Leave
        // enough room for the receiver's badge on entry, including local.4.
        let (x, y) = match side {
            SideName::Left => (max_x - 144.min(max_x / 2), pos),
            SideName::Right => (3, pos),
            SideName::Top => (pos, max_y - 54.min(max_y / 2)),
            SideName::Bottom => (pos, 3),
        };
        Self {
            x: x.clamp(0, max_x),
            y: y.clamp(0, max_y),
            max_x,
            max_y,
        }
    }
    fn advance(&mut self, dx: i32, dy: i32) -> (u16, u16) {
        self.x = (self.x + i64::from(dx)).clamp(0, self.max_x);
        self.y = (self.y + i64::from(dy)).clamp(0, self.max_y);
        let norm = |v: i64, max: i64| ((v * 65535 + max / 2) / max.max(1)) as u16;
        (norm(self.x, self.max_x), norm(self.y, self.max_y))
    }
}

pub(super) fn track(
    engine: &EngineHandle,
    edge: &FileEdge,
    gesture: &Gesture,
    count: usize,
    replies: &Receiver<DragNotice>,
) -> Result<Option<OfferId>, String> {
    #[cfg(target_os = "macos")]
    if gesture.unavailable() {
        return Err("Allow Input Monitoring for Tetituts on this Mac, then reopen the app.".into());
    }
    let mut cursor = Pointer::new(
        edge.side,
        edge.target_size,
        edge.target_offset,
        edge.end - edge.start,
        gesture.along,
    );
    let offer = edge.new_gesture().map_err(|e| e.to_string())?;
    let send = |event| {
        engine
            .call(EngineCommand::SendGesture {
                edge: Box::new(edge.clone()),
                offer,
                event,
            })
            .map(|_| ())
            .map_err(|e| e.message)
    };
    let matches =
        |n: &DragNotice| n.peer == edge.peer && n.session == edge.session && n.offer == offer;
    let (x, y) = cursor.advance(0, 0);
    let start = (cursor.x, cursor.y);
    let count = u16::try_from(count).map_err(|_| "Too many files.")?;
    send(G::Enter {
        monitor: edge.target_monitor.clone(),
        count,
        x,
        y,
    })?;
    let began = Instant::now();
    let mut sent = began;
    loop {
        if replies
            .try_iter()
            .any(|n| matches(&n) && n.event == G::Rejected)
        {
            return Err("The receiver could not start the drop. Check its open folder and that it accepts dropped files, then try again.".into());
        }
        let (phase, dx, dy) = gesture.sample();
        let (x, y) = cursor.advance(dx, dy);
        if phase == Phase::Cancelled || began.elapsed() >= Duration::from_secs(44) {
            let _ = send(G::Cancel);
            return Ok(None);
        }
        if phase == Phase::Released {
            // A tap on the strip, or a mouse with no relative input, is not a drop.
            if (cursor.x - start.0).abs() + (cursor.y - start.1).abs() < 5 {
                let _ = send(G::Cancel);
                return Err(NO_MOVEMENT.into());
            }
            send(G::Release { x, y })?;
            let deadline = Instant::now() + FOLDER_DROP_WAIT;
            while let Ok(n) =
                replies.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                if matches(&n) {
                    return if n.event == G::Placed {
                        Ok(Some(offer))
                    } else {
                        Err(INVALID_FOLDER.into())
                    };
                }
            }
            let _ = send(G::Cancel);
            return Err(
                "The receiving computer did not confirm the drop. Nothing was sent.".into(),
            );
        }
        if dx != 0 || dy != 0 || sent.elapsed() >= Duration::from_millis(250) {
            send(G::Move { x, y })?;
            sent = Instant::now();
        }
        thread::sleep(TICK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn entry_stays_inside_a_partial_edge_and_round_trips_windows_pixels() {
        for span in [1, 400, 1080, 2160] {
            for pixel in 0..span {
                let along = (pixel * 65535 / span) as u16;
                let p = Pointer::new(SideName::Right, (3840, 3000), 111, span, along);
                assert_eq!(p.y, 111 + i64::from(pixel));
            }
            let p = Pointer::new(SideName::Top, (3840, 3000), 111, span, u16::MAX);
            assert_eq!(p.x, 111 + i64::from(span) - 1);
        }
    }

    #[test]
    fn entry_side_offset_and_clamping() {
        for (side, x, y) in [
            (SideName::Right, 3, 300),
            (SideName::Left, 855, 300),
            (SideName::Top, 300, 545),
            (SideName::Bottom, 300, 3),
        ] {
            let mut p = Pointer::new(side, (1000, 600), 100, 400, 32768);
            assert_eq!((p.x, p.y), (x, y));
            assert_eq!(p.advance(i32::MIN, i32::MAX), (0, u16::MAX));
            assert_eq!(p.advance(i32::MAX, i32::MIN), (u16::MAX, 0));
        }
    }
}
