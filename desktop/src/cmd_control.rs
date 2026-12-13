//! Perintah kendali: focus_set, take_over, broadcast_start, broadcast_stop.
//!
//! Perintah: diteruskan ke engine lewat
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
pub fn focus_set(
    rt: tauri::State<'_, Rt>,
    target: FocusTarget,
    request_id: Option<u64>,
) -> Result<(), EngineError> {
    let cmd = match (target, request_id) {
        (target, None) => EngineCommand::Focus(target),
        (FocusTarget::Peer(peer), Some(request_id @ 1..=9_007_199_254_740_991)) => {
            EngineCommand::RequestFocus { peer, request_id }
        }
        _ => {
            return Err(invalid(
                "A focus request ID must be a positive safe integer for a peer.",
            ))
        }
    };
    done(&rt, cmd)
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
        return Err(invalid(format!("Select 1 to {MAX_MEMBERS} members.")));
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
        focus_set(h.rt(), FocusTarget::Local, None).unwrap();
        focus_set(h.rt(), FocusTarget::Peer([9; 32]), None).unwrap();
        focus_set(h.rt(), FocusTarget::Peer([9; 32]), Some(42)).unwrap();
        take_over(h.rt()).unwrap();
        broadcast_stop(h.rt()).unwrap();
        assert_eq!(
            h.sent(),
            vec![
                EngineCommand::Focus(FocusTarget::Local),
                EngineCommand::Focus(FocusTarget::Peer([9; 32])),
                EngineCommand::RequestFocus {
                    peer: [9; 32],
                    request_id: 42
                },
                EngineCommand::TakeOver,
                EngineCommand::BroadcastStop
            ]
        );
    }

    #[test]
    fn invalid_focus_request_ids_never_reach_the_engine() {
        let h = Harness::new();
        for id in [0, 1 << 53] {
            assert!(focus_set(h.rt(), FocusTarget::Peer([9; 32]), Some(id)).is_err());
        }
        assert!(focus_set(h.rt(), FocusTarget::Local, Some(1)).is_err());
        assert!(h.sent().is_empty());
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
