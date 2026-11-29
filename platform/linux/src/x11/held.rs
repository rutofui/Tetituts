//! Logika MURNI pelepasan massal kontrol yang tertahan (dites di host mana pun; `inject` memakainya).

use std::collections::BTreeMap;
use std::io;

/// Mencoba melepas SEMUA entri `held` lewat `post(kunci, kode)`. Yang berhasil dihapus dari `held`;
/// yang gagal tetap tercatat agar dapat dicoba lagi. Galat pertama dikembalikan setelah semua dicoba.
pub fn release_all<K: Ord + Copy, C: Copy>(
    held: &mut BTreeMap<K, C>,
    mut post: impl FnMut(K, C) -> io::Result<()>,
) -> io::Result<()> {
    let pending: Vec<(K, C)> = held.iter().map(|(k, c)| (*k, *c)).collect();
    let mut first_err = None;
    for (key, code) in pending {
        match post(key, code) {
            Ok(()) => {
                held.remove(&key);
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Pembersihan masih tertunda bila ada pelepasan roda tertunda atau kontrol tertahan.
pub fn cleanup_pending<K, C>(scroll_release: Option<u8>, held: &BTreeMap<K, C>) -> bool {
    scroll_release.is_some() || !held.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_released_empties_held() {
        let mut held = BTreeMap::from([(1u8, 10u8), (2, 20), (3, 30)]);
        let mut posted = Vec::new();
        release_all(&mut held, |k, c| {
            posted.push((k, c));
            Ok(())
        })
        .unwrap();
        assert!(held.is_empty());
        assert_eq!(posted, [(1, 10), (2, 20), (3, 30)]);
    }

    #[test]
    fn failure_stays_held_first_error_returned_rest_tried() {
        let mut held = BTreeMap::from([(1u8, 10u8), (2, 20), (3, 30), (4, 40)]);
        let mut tried = Vec::new();
        let err = release_all(&mut held, |k, _| {
            tried.push(k);
            match k {
                2 => Err(io::Error::other("dua")),
                3 => Err(io::Error::other("tiga")),
                _ => Ok(()),
            }
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "dua");
        assert_eq!(tried, [1, 2, 3, 4]);
        assert_eq!(held.keys().copied().collect::<Vec<_>>(), [2, 3]);
        // Percobaan ulang berhasil mengosongkan.
        release_all(&mut held, |_, _| Ok(())).unwrap();
        assert!(held.is_empty());
    }

    #[test]
    fn cleanup_pending_tracks_held_and_scroll() {
        let mut held: BTreeMap<u8, u8> = BTreeMap::new();
        assert!(!cleanup_pending(None, &held));
        assert!(cleanup_pending(Some(4), &held));
        held.insert(1, 1);
        assert!(cleanup_pending(None, &held));
    }
}
