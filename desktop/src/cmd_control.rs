//! Perintah kendali (K-5): focus_set, take_over, broadcast_start, broadcast_stop.
//!
//! Perintah K-5 (WS-02 kerangka, WS-40 S2 badan): diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `target`: `FocusTarget` (`{type:"local"}` | `{type:"peer", peer}`); `members`: `Vec<BroadcastMember>` (`{ peer, monitor }`, tidak kosong, <= 256, `monitor` u16); `mode`: `BroadcastModeView` (`keyboard|pointer|both`).

use crate::app_rt::Rt;
use crate::cmd_state::{done, invalid};
use tetituts::engine::api::{BroadcastMember, BroadcastModeView, EngineCommand, EngineError};
use tetituts::proto::FocusTarget;

/// Batas wajar anggota Broadcast di batas IPC.
const MAX_MEMBERS: usize = 256;

#[tauri::command(async, rename_all = "snake_case")]
pub fn focus_set(rt: tauri::State<'_, Rt>, target: FocusTarget) -> Result<(), EngineError> {
    done(&rt, EngineCommand::Focus(target))
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn take_over(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    done(&rt, EngineCommand::TakeOver)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn broadcast_start(
    rt: tauri::State<'_, Rt>,
    members: Vec<BroadcastMember>,
    mode: BroadcastModeView,
) -> Result<(), EngineError> {
    if members.is_empty() || members.len() > MAX_MEMBERS {
        return Err(invalid(format!("members: harus 1..={MAX_MEMBERS} anggota")));
    }
    done(
        &rt,
        EngineCommand::BroadcastStart {
            members: members.into_iter().map(Into::into).collect(),
            mode: mode.into(),
        },
    )
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn broadcast_stop(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    done(&rt, EngineCommand::BroadcastStop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd_state::testkit::Harness;
    use tetituts::broadcast::Mode;

    #[test]
    fn focus_takeover_and_stop_are_forwarded() {
        let h = Harness::new();
        focus_set(h.rt(), FocusTarget::Local).unwrap();
        focus_set(h.rt(), FocusTarget::Peer([9; 32])).unwrap();
        take_over(h.rt()).unwrap();
        broadcast_stop(h.rt()).unwrap();
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::Focus(FocusTarget::Local),
                EngineCommand::Focus(FocusTarget::Peer([9; 32])),
                EngineCommand::TakeOver,
                EngineCommand::BroadcastStop
            ]
        );
    }

    #[test]
    fn broadcast_start_maps_members_and_mode() {
        let h = Harness::new();
        let members = vec![
            BroadcastMember {
                peer: [1; 32],
                monitor: 0,
            },
            BroadcastMember {
                peer: [2; 32],
                monitor: 65535,
            },
        ];
        broadcast_start(h.rt(), members, BroadcastModeView::Pointer).unwrap();
        assert_eq!(
            h.sent(),
            vec![EngineCommand::BroadcastStart {
                members: vec![([1; 32], 0), ([2; 32], 65535)],
                mode: Mode::Pointer
            }]
        );
    }

    #[test]
    fn broadcast_start_rejects_empty_or_huge_member_list() {
        let h = Harness::new();
        let m = BroadcastMember {
            peer: [1; 32],
            monitor: 0,
        };
        for members in [Vec::new(), vec![m; MAX_MEMBERS + 1]] {
            let e = broadcast_start(h.rt(), members, BroadcastModeView::Both).unwrap_err();
            assert_eq!(e.code, "argumen_tidak_valid");
        }
        assert!(h.sent().is_empty());
    }
}
