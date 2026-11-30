//! WS-20 SC: hanya logika murni kursor. Tidak memanggil freeze/hide/warp nyata (akan mengganggu
//! sesi pengguna); `position()` hanya membaca (`CGEventCreate(NULL)`), tanpa izin apa pun.
#![cfg(target_os = "macos")]

use platform_macos::cursor::{position, HideState};

#[test]
fn input_cursor_position_is_readable_and_finite() {
    let (x, y) = position().expect("posisi kursor");
    assert!(x.is_finite() && y.is_finite());
}

#[test]
fn input_cursor_hide_bookkeeping_is_balanced_across_cycles() {
    let mut s = HideState::default();
    let mut shows = 0;
    for _ in 0..3 {
        // hide berulang hanya diteruskan sekali per siklus.
        let mut os_hides = 0;
        for _ in 0..4 {
            if s.want_hide() {
                os_hides += 1;
                s.mark_hidden();
            }
        }
        assert_eq!(os_hides, 1);
        while s.take_show() {
            shows += 1;
        }
        assert!(!s.is_hidden());
    }
    assert_eq!(shows, 3);
}
