//! Perintah kendali: focus_set, take_over, retry_capture, retry_remote_input, broadcast_start, broadcast_stop.
//!
//! Perintah: diteruskan ke engine lewat
//! `tauri::State<'_, Rt>`; perintah engine memakai `#[tauri::command(async)]`.
//! Argumen ditolak di batas IPC dengan `argumen_tidak_valid` tanpa memanggil engine.
//! Argumen JSON memakai `snake_case` (`rename_all`, kontrak D-b). Pilihan tipe argumen:
//! - `target`: `FocusTarget` (`{type:"local"}` | `{type:"peer", peer}`); `members`: `Vec<BroadcastMember>` (`{ peer, monitor }`, tidak kosong, <= 256, `monitor` u16); `mode`: `BroadcastModeView` (`keyboard|pointer|both`).

use crate::app_rt::Rt;
use crate::ipc::invalid;
use tetituts::engine::api::{
    BroadcastMember, BroadcastModeView, DisplayReview, EngineCommand, EngineError,
};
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
    rt.done(cmd)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn take_over(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    rt.done(EngineCommand::TakeOver)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn retry_capture(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    rt.done(EngineCommand::RetryCapture)
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn retry_remote_input(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    rt.done(EngineCommand::RetryRemoteInput)
}

/// Older desktop clients send only a peer and index. A newer client always
/// supplies a complete review for every member in the same invocation.
#[derive(serde::Deserialize)]
pub struct SelectedMember {
    #[serde(flatten)]
    member: BroadcastMember,
    review: Option<DisplayReview>,
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn broadcast_start(
    rt: tauri::State<'_, Rt>,
    members: Vec<SelectedMember>,
    mode: BroadcastModeView,
) -> Result<(), EngineError> {
    if members.is_empty() || members.len() > MAX_MEMBERS {
        return Err(invalid(format!("Select 1 to {MAX_MEMBERS} members.")));
    }
    let mut seen = std::collections::BTreeSet::new();
    if !members.iter().all(|m| seen.insert(m.member.peer)) {
        return Err(invalid("Select each computer only once for Broadcast."));
    }
    if members.iter().any(|m| m.review.is_some()) {
        let members = members
            .into_iter()
            .map(|m| {
                let review = m
                    .review
                    .filter(|r| {
                        !r.monitor_id.is_empty()
                            && r.monitor_id.len() <= tetituts::proto::MAX_MONITOR_ID_BYTES
                            && crate::ipc::session_id(&r.session).is_some()
                    })
                    .ok_or_else(|| invalid("Review the monitor for each selected computer."))?;
                Ok((m.member, review))
            })
            .collect::<Result<_, EngineError>>()?;
        return rt.done(EngineCommand::BroadcastReviewed {
            members,
            mode: mode.into(),
        });
    }
    rt.done(EngineCommand::BroadcastStart {
        members: members.into_iter().map(|m| m.member.into()).collect(),
        mode: mode.into(),
    })
}

#[tauri::command(async, rename_all = "snake_case")]
pub fn broadcast_stop(rt: tauri::State<'_, Rt>) -> Result<(), EngineError> {
    rt.done(EngineCommand::BroadcastStop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Harness;
    use tetituts::broadcast::Mode;

    #[test]
    fn focus_takeover_and_stop_are_forwarded() {
        let h = Harness::new();
        focus_set(h.rt(), FocusTarget::Local, None).unwrap();
        focus_set(h.rt(), FocusTarget::Peer([9; 32]), None).unwrap();
        focus_set(h.rt(), FocusTarget::Peer([9; 32]), Some(42)).unwrap();
        take_over(h.rt()).unwrap();
        retry_capture(h.rt()).unwrap();
        retry_remote_input(h.rt()).unwrap();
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
                EngineCommand::RetryCapture,
                EngineCommand::RetryRemoteInput,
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
        let members = members
            .into_iter()
            .map(|member| SelectedMember {
                member,
                review: None,
            })
            .collect();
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
    fn broadcast_review_must_be_complete_and_unique() {
        use serde_json::json;
        let h = Harness::new();
        let first = json!({"peer":"01".repeat(32), "monitor":0,
            "review":{"session":"9007199254740993", "monitor_id":"screen-a"}});
        let legacy = json!({"peer":"02".repeat(32), "monitor":0});
        let start = |input| {
            broadcast_start(
                h.rt(),
                serde_json::from_value(input).unwrap(),
                BroadcastModeView::Both,
            )
        };
        for invalid in [
            json!([first, first]),
            json!([first, legacy]),
            json!([{"peer":"01".repeat(32), "monitor":0, "review":{"session":"001","monitor_id":"a"}}]),
        ] {
            assert!(start(invalid).is_err());
        }
        assert!(h.sent().is_empty());
        start(json!([first])).unwrap();
        assert!(
            matches!(h.sent().as_slice(), [EngineCommand::BroadcastReviewed{members,..}]
            if members.len()==1 && members[0].1.session=="9007199254740993" && members[0].1.monitor_id=="screen-a")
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
            let members = members
                .into_iter()
                .map(|member| SelectedMember {
                    member,
                    review: None,
                })
                .collect();
            let e = broadcast_start(h.rt(), members, BroadcastModeView::Both).unwrap_err();
            assert_eq!(e.code, "argumen_tidak_valid");
        }
        assert!(h.sent().is_empty());
    }
}
