use super::*;
use crate::transfer_manifest::{
    validate, EntryKind, ManifestEntry, ValidatedManifest, MAX_DEPTH, MAX_ENTRIES,
};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::time::{Duration, Instant};
use std::{fs, io::ErrorKind, path::PathBuf};
use tempfile::TempDir;

fn destination() -> (TempDir, PathBuf) {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().canonicalize().unwrap();
    (temporary, path)
}

fn manifest(entries: &[(&str, EntryKind, u64)]) -> ValidatedManifest {
    validate(
        entries
            .iter()
            .map(|&(path, kind, size)| ManifestEntry {
                path: path.into(),
                kind,
                size,
            })
            .collect(),
    )
    .unwrap()
}

fn hash(value: &[u8]) -> [u8; 32] {
    Sha256::digest(value).into()
}

#[test]
fn forced_staging_collision_preserves_existing_directory_and_contents() {
    let tmp = tempfile::tempdir().unwrap();
    let root = prepare_receive_dir(tmp.path()).unwrap();
    let name = new_stage_name().unwrap();
    assert!(validate_publish_name(&name).is_err());
    let stage = root.join(&name);
    std::fs::create_dir(&stage).unwrap();
    std::fs::write(stage.join("sentinel"), b"original").unwrap();
    assert_eq!(
        Stage::create(&root, name).err().unwrap().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read(stage.join("sentinel")).unwrap(), b"original");
}

#[test]
fn resumes_in_sequence_and_publishes_one_verified_tree() {
    let (_temporary, path) = destination();
    let offer = manifest(&[
        ("日本語/deeper/content", EntryKind::File, 6),
        ("日本語/empty", EntryKind::File, 0),
        ("empty-dir", EntryKind::Directory, 0),
    ]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b"abcdef"), hash(b"")], 6).unwrap();
    let first = receiver.position().unwrap();
    receiver.write_chunk(first, b"abc").unwrap();
    assert_eq!(
        receiver.publish("received").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(receiver.write_chunk(first, b"abc").is_err());
    let resumed = receiver.position().unwrap();
    assert_eq!(resumed.offset, 3);
    assert!(receiver.write_chunk(resumed, b"defg").is_err());
    receiver.write_chunk(resumed, b"def").unwrap();
    assert_eq!(receiver.position(), None);
    assert!(!path.join("received").exists());

    // An entry created after begin must remain intact.
    fs::write(path.join("received"), b"existing").unwrap();
    assert_eq!(
        receiver.publish("received").unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(path.join("received")).unwrap(), b"existing");
    fs::create_dir(path.join("existing-folder")).unwrap();
    assert_eq!(
        receiver.publish("existing-folder").unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    receiver.publish("chosen-folder").unwrap();
    let published = path.join("chosen-folder");
    assert_eq!(
        fs::read(published.join("日本語").join("deeper").join("content")).unwrap(),
        b"abcdef"
    );
    assert_eq!(
        fs::read(published.join("日本語").join("empty")).unwrap(),
        b""
    );
    #[cfg(windows)]
    for rel in ["deeper/content", "empty"] {
        let mut stream = published.join("日本語").join(rel).into_os_string();
        stream.push(":Zone.Identifier");
        assert_eq!(fs::read(stream).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    assert!(published.join("empty-dir").is_dir());
    assert_eq!(fs::read_dir(path).unwrap().count(), 3);
}

/// macOS attaches the `com.apple.quarantine` extended attribute to received files.
#[cfg(target_os = "macos")]
#[test]
fn received_files_are_quarantined_on_macos() {
    let (_temporary, path) = destination();
    let offer = manifest(&[
        ("a/isi", EntryKind::File, 3),
        ("kosong", EntryKind::File, 0),
    ]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b"abc"), hash(b"")], 3).unwrap();
    let at = receiver.position().unwrap();
    receiver.write_chunk(at, b"abc").unwrap();
    receiver.publish("terima").unwrap();
    for f in ["terima/a/isi", "terima/kosong"] {
        let mut buf = [0u8; 128];
        let n = rustix::fs::getxattr(path.join(f), "com.apple.quarantine", &mut buf)
            .unwrap_or_else(|e| panic!("{f}: {e}"));
        let v = std::str::from_utf8(&buf[..n]).unwrap();
        assert!(
            v.starts_with("0081;") && v.ends_with(";Tetituts;"),
            "{f}: {v}"
        );
    }
}

#[test]
fn invalid_chunks_preserve_the_accepted_prefix_for_retry() {
    let (_temporary, path) = destination();
    let bytes = vec![42; MAX_CHUNK_BYTES + 1];
    let size = bytes.len() as u64;
    let offer = manifest(&[
        ("folder", EntryKind::Directory, 0),
        ("empty", EntryKind::File, 0),
        ("folder/file", EntryKind::File, size),
    ]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(&bytes)], size).unwrap();
    let start = ReceivePosition {
        file_index: 2,
        offset: 0,
    };
    assert_eq!(receiver.position(), Some(start));
    for invalid in [&[][..], &bytes[..]] {
        assert_eq!(
            receiver.write_chunk(start, invalid).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(receiver.position(), Some(start));
    }
    receiver
        .write_chunk(start, &bytes[..MAX_CHUNK_BYTES])
        .unwrap();
    let tail = ReceivePosition {
        offset: MAX_CHUNK_BYTES as u64,
        ..start
    };
    assert_eq!(receiver.position(), Some(tail));
    assert!(receiver.write_chunk(start, &bytes[..1]).is_err());
    assert_eq!(receiver.position(), Some(tail));
    receiver
        .write_chunk(tail, &bytes[MAX_CHUNK_BYTES..])
        .unwrap();
    assert!(receiver.is_complete());
    receiver.publish_entries(&[], ok).unwrap();
    assert_eq!(fs::read(path.join("folder").join("file")).unwrap(), bytes);
    assert_no_staging(&path);
}

#[test]
fn dropping_a_partial_receive_releases_the_file_before_cleanup() {
    let (_temporary, path) = destination();
    let offer = manifest(&[("folder/file", EntryKind::File, 4)]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b"data")], 4).unwrap();
    receiver
        .write_chunk(receiver.position().unwrap(), b"da")
        .unwrap();
    drop(receiver);
    assert!(names(&path).is_empty());
}

#[test]
fn destination_setup_counts_explicit_entries_and_keeps_digest_order_across_empty_files() {
    let (_tmp, path) = destination();
    let entries = [
        ("outer/middle/first", EntryKind::File, 3),
        ("outer/middle/empty", EntryKind::File, 0),
        ("outer", EntryKind::Directory, 0),
        ("second", EntryKind::File, 4),
        ("trailing", EntryKind::File, 0),
    ];
    let hashes = vec![hash(b"abc"), hash(b""), hash(b"last"), hash(b"")];
    let mut counts = Vec::new();
    let mut receiver = Receiver::begin_with_progress(
        &path,
        manifest(&entries),
        hashes.clone(),
        7,
        |_, _| Ok(()),
        |n| {
            counts.push(n);
            Ok(())
        },
    )
    .unwrap();
    counts.dedup();
    assert_eq!(counts, vec![0, 1, 2, 3, 4, 5]);
    for (i, bytes) in [(0, b"abc".as_slice()), (3, b"last".as_slice())] {
        let position = receiver.position().unwrap();
        assert_eq!(position.file_index, i);
        receiver.write_chunk(position, bytes).unwrap();
    }
    assert!(receiver.is_complete());
    receiver.publish("out").unwrap();
    assert_eq!(
        fs::read(path.join("out/outer/middle/first")).unwrap(),
        b"abc"
    );
    assert_eq!(fs::read(path.join("out/second")).unwrap(), b"last");
    for file in ["out/outer/middle/empty", "out/trailing"] {
        assert_eq!(fs::metadata(path.join(file)).unwrap().len(), 0);
    }
    let mut corrupt = hashes;
    corrupt[3] = hash(b"bad");
    let err = Receiver::begin(&path, manifest(&entries), corrupt, 7)
        .err()
        .unwrap();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_no_staging(&path);
}

#[test]
fn destination_setup_cancellation_stops_at_the_current_item_and_cleans_staging() {
    let (_tmp, path) = destination();
    let entries = [
        ("one", EntryKind::Directory, 0),
        ("one/empty", EntryKind::File, 0),
        ("nested/two", EntryKind::File, 1),
        ("more", EntryKind::File, 0),
    ];
    for stop in 0..=entries.len() as u32 {
        let mut last = None;
        let mut recorded = false;
        let result = Receiver::begin_with_progress(
            &path,
            manifest(&entries),
            vec![hash(b""), hash(b"a"), hash(b"")],
            1,
            |_, _| {
                recorded = true;
                Ok(())
            },
            |prepared| {
                assert!(prepared <= stop);
                last = Some(prepared);
                if prepared == stop {
                    return Err(ErrorKind::Interrupted.into());
                }
                Ok(())
            },
        );
        assert_eq!(result.err().unwrap().kind(), ErrorKind::Interrupted);
        assert_eq!(last, Some(stop));
        assert_eq!(recorded, stop > 0);
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
    }
}

#[test]
fn rejects_invalid_quota_digest_and_cleans_cancelled_receives() {
    let (_temporary, path) = destination();
    let offer = manifest(&[("nested/content", EntryKind::File, 4)]);
    assert!(Receiver::begin(&path, offer.clone(), vec![hash(b"data")], 3).is_err());
    assert!(Receiver::begin(&path, offer.clone(), vec![], 4).is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);

    let mut cancelled = Receiver::begin(&path, offer.clone(), vec![hash(b"data")], 4).unwrap();
    cancelled
        .write_chunk(cancelled.position().unwrap(), b"dat")
        .unwrap();
    cancelled.cancel().unwrap();
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);

    let mut corrupt = Receiver::begin(&path, offer, vec![hash(b"data")], 4).unwrap();
    assert_eq!(
        corrupt
            .write_chunk(corrupt.position().unwrap(), b"fail")
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );
    assert!(corrupt.publish("unexpected").is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);

    let offer = manifest(&[
        ("verified", EntryKind::File, 4),
        ("corrupt", EntryKind::File, 4),
    ]);
    let mut receiver =
        Receiver::begin(&path, offer, vec![hash(b"data"), hash(b"data")], 8).unwrap();
    receiver
        .write_chunk(receiver.position().unwrap(), b"data")
        .unwrap();
    assert!(receiver
        .write_chunk(receiver.position().unwrap(), b"fail")
        .is_err());
    assert!(receiver.publish("unexpected").is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
}

#[test]
fn bounds_implicit_directories_before_opening_destination() {
    let suffix = "/x".repeat(MAX_DEPTH - 1);
    let entries = (0..=MAX_ENTRIES / MAX_DEPTH)
        .map(|index| ManifestEntry {
            path: format!("branch-{index}{suffix}"),
            kind: EntryKind::File,
            size: 0,
        })
        .collect();
    let offer = validate(entries).unwrap();
    let (_temporary, path) = destination();
    let result = Receiver::begin(
        &path.join("missing-destination"),
        offer,
        vec![hash(b""); MAX_ENTRIES / MAX_DEPTH + 1],
        0,
    );
    assert_eq!(result.err().unwrap().kind(), ErrorKind::InvalidInput);
}

#[cfg(unix)]
#[test]
fn rejects_links_and_stays_with_the_selected_directory_handle() {
    let (_temporary, path) = destination();
    let selected = path.join("selected");
    let moved = path.join("moved");
    let outside = path.join("outside");
    fs::create_dir(&selected).unwrap();
    fs::create_dir(&outside).unwrap();

    let offer = manifest(&[("folder", EntryKind::Directory, 0)]);
    let mut receiver = Receiver::begin(&selected, offer.clone(), vec![], 0).unwrap();
    fs::rename(&selected, &moved).unwrap();
    symlink(&outside, &selected).unwrap();
    assert!(Receiver::begin(&selected, offer, vec![], 0).is_err());

    symlink(&outside, moved.join("occupied")).unwrap();
    assert_eq!(
        receiver.publish("occupied").unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    receiver.publish("verified").unwrap();
    assert!(moved.join("verified/folder").is_dir());
    assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
}

#[test]
fn rejects_aliases_on_volumes_that_equate_unicode_spellings() {
    let (_temporary, path) = destination();
    fs::create_dir(path.join("caf\u{e9}")).unwrap();
    let normalizes = path.join("cafe\u{301}").exists();
    fs::remove_dir(path.join("caf\u{e9}")).unwrap();

    let offer = manifest(&[
        ("caf\u{e9}/one", EntryKind::File, 0),
        ("cafe\u{301}/two", EntryKind::File, 0),
    ]);
    let receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0);
    if normalizes {
        assert!(receiver.is_err());
    } else {
        receiver.unwrap().cancel().unwrap();
    }
    assert_eq!(fs::read_dir(path).unwrap().count(), 0);
}

// ---- WS-15: publish_entries, prepare_receive_dir, Cache ----

fn names(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn assert_no_staging(path: &Path) {
    for name in names(path) {
        assert!(!name.starts_with(".tetituts-"), "staging left: {name}");
    }
}

fn ok() -> io::Result<()> {
    Ok(())
}

/// Write each nonempty file in one chunk in manifest order.
fn feed(receiver: &mut Receiver, contents: &[&[u8]]) {
    for content in contents {
        let position = receiver.position().unwrap();
        receiver.write_chunk(position, content).unwrap();
    }
    assert_eq!(receiver.position(), None);
    assert!(receiver.is_complete());
}

#[test]
fn publishing_full_volume_preserves_completed_entries_and_pending_bytes() {
    for kind in [ErrorKind::StorageFull, ErrorKind::QuotaExceeded] {
        let (_tmp, dir) = destination();
        let offer = manifest(&[("a", EntryKind::File, 3), ("b", EntryKind::File, 3)]);
        let mut receiver =
            Receiver::begin(&dir, offer, vec![hash(b"one"), hash(b"two")], 6).unwrap();
        feed(&mut receiver, &[b"one", b"two"]);
        let stage = dir.join(&names(&dir)[0]);
        let mut rename = Stage::entry_mover();
        let mut progress = Vec::new();
        let err = receiver
            .publish_entries_with(
                &[],
                ok,
                |s, from, to| {
                    if from == "b" {
                        Err(io::Error::from(kind))
                    } else {
                        rename(s, from, to)
                    }
                },
                |n| progress.push(n),
            )
            .unwrap_err();
        assert_eq!(progress, [1]);
        assert_eq!(err.kind(), kind);
        assert_eq!(
            receiver.outcomes(),
            vec![(0, PublishOutcome::Published { renamed: None })]
        );
        assert_eq!(receiver.pending(), [1]);
        assert_eq!(fs::read(dir.join("a")).unwrap(), b"one");
        assert_eq!(fs::read(stage.join("b")).unwrap(), b"two");
        assert!(!dir.join("b").exists());
        receiver.cancel().unwrap();
        assert_no_staging(&dir);
        assert_eq!(fs::read(dir.join("a")).unwrap(), b"one");
    }
}

#[cfg(unix)]
#[test]
fn unsupported_exclusive_rename_preserves_staged_payload_and_destination() {
    use rustix::io::Errno;
    let (_tmp, dir) = destination();
    let offer = manifest(&[("payload", EntryKind::File, 3)]);
    let mut receiver = Receiver::begin(&dir, offer, vec![hash(b"new")], 3).unwrap();
    feed(&mut receiver, &[b"new"]);
    let stage = dir.join(&names(&dir)[0]);
    fs::write(dir.join("sentinel"), b"original").unwrap();

    // Exercise both an absent target and a rename to an existing user file.
    for errno in [Errno::INVAL, Errno::NOTSUP, Errno::OPNOTSUPP, Errno::NOSYS] {
        for actions in [vec![], vec![(0, PublishAction::Rename("sentinel".into()))]] {
            let err = receiver
                .publish_entries_with(
                    &actions,
                    ok,
                    |_, _, _| Err(unix::rename_error(errno)),
                    |_| panic!("no decision"),
                )
                .unwrap_err();
            assert_eq!(err.kind(), ErrorKind::Unsupported);
            assert_eq!(fs::read(stage.join("payload")).unwrap(), b"new");
            assert_eq!(fs::read(dir.join("sentinel")).unwrap(), b"original");
            assert!(!dir.join("payload").exists());
            assert_eq!(receiver.pending(), [0]);
            assert!(receiver.outcomes().is_empty());
        }
    }
    receiver.publish_entries(&[], ok).unwrap();
    assert_eq!(fs::read(dir.join("payload")).unwrap(), b"new");
    assert_no_staging(&dir);
}

#[test]
fn publishes_empty_nested_and_unicode_entries_one_by_one() {
    let (_temporary, path) = destination();
    let offer = manifest(&[
        ("kosong", EntryKind::File, 0),
        ("日本語/dalam/isi", EntryKind::File, 3),
        ("日本語/dalam/kosong", EntryKind::File, 0),
        ("folder-kosong", EntryKind::Directory, 0),
    ]);
    let hashes = vec![hash(b""), hash(b"abc"), hash(b"")];
    let mut receiver = Receiver::begin(&path, offer, hashes, 3).unwrap();
    assert_eq!(
        receiver.top_level(),
        vec![
            (0, "kosong".to_owned()),
            (1, "日本語".to_owned()),
            (3, "folder-kosong".to_owned())
        ]
    );
    feed(&mut receiver, &[b"abc"]);
    assert_eq!(receiver.pending(), vec![0, 1, 3]);
    let mut progress = Vec::new();
    let results = receiver
        .publish_with_progress(&[], ok, |n| progress.push(n))
        .unwrap();
    assert_eq!(progress, [1, 2, 3]);
    let published = PublishOutcome::Published { renamed: None };
    assert_eq!(
        results,
        vec![
            (0, published.clone()),
            (1, published.clone()),
            (3, published)
        ]
    );
    assert!(receiver.pending().is_empty());
    assert_eq!(receiver.outcomes(), results);
    assert_eq!(fs::read(path.join("kosong")).unwrap(), b"");
    assert_eq!(
        fs::read(path.join("日本語").join("dalam").join("isi")).unwrap(),
        b"abc"
    );
    assert_eq!(
        fs::read(path.join("日本語").join("dalam").join("kosong")).unwrap(),
        b""
    );
    assert!(path.join("folder-kosong").is_dir());
    assert_eq!(names(&path).len(), 3);
    // Another call does nothing. Whole-transfer publication is now unavailable.
    assert!(receiver.publish_entries(&[], ok).unwrap().is_empty());
    assert_eq!(
        receiver.publish("x").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    receiver.cancel().unwrap();
    assert_eq!(names(&path).len(), 3);
}

#[test]
fn directory_only_and_empty_file_manifests_are_complete_immediately() {
    let (_temporary, path) = destination();
    let offer = manifest(&[("d/e", EntryKind::Directory, 0), ("z", EntryKind::File, 0)]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b"")], 0).unwrap();
    assert_eq!(receiver.position(), None);
    assert!(receiver.is_complete());
    // Implicit top-level directory `d` takes the index of its first child.
    assert_eq!(
        receiver.top_level(),
        vec![(0, "d".to_owned()), (1, "z".to_owned())]
    );
    receiver.publish_entries(&[], ok).unwrap();
    assert!(path.join("d").join("e").is_dir());
    assert_eq!(fs::read(path.join("z")).unwrap(), b"");
    assert_no_staging(&path);

    let offer = manifest(&[("a/b", EntryKind::File, 0), ("a", EntryKind::Directory, 0)]);
    let receiver = Receiver::begin(&path, offer, vec![hash(b"")], 0).unwrap();
    assert_eq!(receiver.top_level(), vec![(1, "a".to_owned())]);
    receiver.cancel().unwrap();
    assert_no_staging(&path);
}

fn conflict_receiver(path: &Path) -> Receiver {
    let offer = manifest(&[("one", EntryKind::File, 3), ("two", EntryKind::File, 3)]);
    let mut receiver = Receiver::begin(path, offer, vec![hash(b"uno"), hash(b"dos")], 6).unwrap();
    fs::write(path.join("two"), b"existing").unwrap();
    feed(&mut receiver, &[b"uno", b"dos"]);
    let published = PublishOutcome::Published { renamed: None };
    assert_eq!(
        receiver.publish_entries(&[], ok).unwrap(),
        vec![(0, published), (1, PublishOutcome::Conflict)]
    );
    assert_eq!(receiver.pending(), vec![1]);
    assert_eq!(fs::read(path.join("one")).unwrap(), b"uno");
    assert_eq!(fs::read(path.join("two")).unwrap(), b"existing");
    receiver
}

#[test]
fn conflict_needs_an_explicit_retry_even_when_the_name_becomes_free() {
    let (_temporary, path) = destination();
    let mut receiver = conflict_receiver(&path);
    fs::remove_file(path.join("two")).unwrap();
    let results = receiver
        .publish_entries(&[], || panic!("no pending action"))
        .unwrap();
    assert!(results.is_empty());
    assert_eq!(receiver.pending(), [1]);
    assert!(!path.join("two").exists());

    let results = receiver
        .publish_entries(&[(1, PublishAction::Keep)], ok)
        .unwrap();
    assert_eq!(results, [(1, PublishOutcome::Published { renamed: None })]);
    assert_eq!(fs::read(path.join("two")).unwrap(), b"dos");
    assert_no_staging(&path);
}

#[test]
fn reserved_prefix_requires_a_new_name_even_with_mixed_case() {
    let (_temporary, path) = destination();
    let name = ".TeTiTuTs-example";
    assert_eq!(
        validate_publish_name(name).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let offer = manifest(&[(name, EntryKind::File, 0)]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b"")], 0).unwrap();
    assert_eq!(
        receiver.publish_entries(&[], ok).unwrap(),
        [(0, PublishOutcome::Conflict)]
    );
    assert!(!path.join(name).exists());
    receiver
        .publish_entries(&[(0, PublishAction::Rename("safe".into()))], ok)
        .unwrap();
    assert!(path.join("safe").is_file());
    assert_no_staging(&path);
}

#[test]
fn conflict_then_rename() {
    let (_temporary, path) = destination();
    let mut receiver = conflict_receiver(&path);
    let results = receiver
        .publish_entries(&[(1, PublishAction::Rename("two-b".into()))], ok)
        .unwrap();
    assert_eq!(
        results,
        vec![(
            1,
            PublishOutcome::Published {
                renamed: Some("two-b".into())
            }
        )]
    );
    assert_eq!(names(&path), vec!["one", "two", "two-b"]);
    assert_eq!(fs::read(path.join("two-b")).unwrap(), b"dos");
    assert_eq!(fs::read(path.join("two")).unwrap(), b"existing");
    assert!(receiver.pending().is_empty());
}

#[test]
fn conflict_then_skip() {
    let (_temporary, path) = destination();
    let mut receiver = conflict_receiver(&path);
    // Renaming to another occupied name still conflicts.
    assert_eq!(
        receiver
            .publish_entries(&[(1, PublishAction::Rename("one".into()))], ok)
            .unwrap(),
        vec![(1, PublishOutcome::Conflict)]
    );
    let results = receiver
        .publish_entries(&[(1, PublishAction::Skip)], ok)
        .unwrap();
    assert_eq!(results, vec![(1, PublishOutcome::Skipped)]);
    assert_eq!(names(&path), vec!["one", "two"]);
    assert_eq!(fs::read(path.join("two")).unwrap(), b"existing");
    assert_eq!(receiver.outcomes().len(), 2);
}

#[test]
fn conflict_then_cancel_cleans_staging() {
    let (_temporary, path) = destination();
    let receiver = conflict_receiver(&path);
    receiver.cancel().unwrap();
    assert_eq!(names(&path), vec!["one", "two"]);
    assert_eq!(fs::read(path.join("one")).unwrap(), b"uno");
    assert_eq!(fs::read(path.join("two")).unwrap(), b"existing");
}

#[test]
fn conflict_then_drop_cleans_staging() {
    let (_temporary, path) = destination();
    drop(conflict_receiver(&path));
    assert_eq!(names(&path), vec!["one", "two"]);
}

#[test]
fn revoked_authorization_stops_publication() {
    let (_temporary, path) = destination();
    let offer = manifest(&[
        ("a", EntryKind::File, 0),
        ("b", EntryKind::File, 0),
        ("c", EntryKind::Directory, 0),
    ]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0).unwrap();
    let mut calls = 0;
    let error = receiver
        .publish_entries(&[], || {
            calls += 1;
            if calls == 2 {
                Err(io::Error::from(ErrorKind::PermissionDenied))
            } else {
                Ok(())
            }
        })
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    assert_eq!(
        receiver.outcomes(),
        vec![(0, PublishOutcome::Published { renamed: None })]
    );
    assert_eq!(receiver.pending(), vec![1, 2]);
    assert!(path.join("a").exists());
    assert!(!path.join("b").exists());
    // Restoring permission lets a retry process only the remaining entries.
    let results = receiver.publish_entries(&[], ok).unwrap();
    assert_eq!(results.iter().map(|r| r.0).collect::<Vec<_>>(), vec![1, 2]);
    assert_no_staging(&path);
    assert_eq!(names(&path), vec!["a", "b", "c"]);

    let offer = manifest(&[("a", EntryKind::File, 0), ("b", EntryKind::File, 0)]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0).unwrap();
    let mut calls = 0;
    let result = receiver.publish_entries(&[], || {
        calls += 1;
        if calls == 2 {
            Err(io::Error::from(ErrorKind::PermissionDenied))
        } else {
            Ok(())
        }
    });
    assert!(result.is_err());
    // Existing a conflicts on the first call. The second authorization denies b.
    receiver.cancel().unwrap();
    assert_no_staging(&path);
    assert_eq!(names(&path), vec!["a", "b", "c"]);
}

#[test]
fn revoked_authorization_then_cancel_leaves_published_entry_only() {
    let (_temporary, path) = destination();
    let offer = manifest(&[("a", EntryKind::File, 0), ("b", EntryKind::File, 0)]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0).unwrap();
    let mut calls = 0;
    assert!(receiver
        .publish_entries(&[], || {
            calls += 1;
            if calls == 2 {
                Err(io::Error::from(ErrorKind::PermissionDenied))
            } else {
                Ok(())
            }
        })
        .is_err());
    assert_eq!(receiver.pending(), vec![1]);
    receiver.cancel().unwrap();
    assert_eq!(names(&path), vec!["a"]);
}

#[test]
fn invalid_requests_are_rejected_without_effect() {
    let (_temporary, path) = destination();
    let offer = manifest(&[("a", EntryKind::File, 0), ("b", EntryKind::File, 0)]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0).unwrap();
    let mut authorized = 0;
    let mut count = || {
        authorized += 1;
        Ok(())
    };
    let kind = |result: io::Result<Vec<(u32, PublishOutcome)>>| result.unwrap_err().kind();
    assert_eq!(
        kind(receiver.publish_entries(
            &[(0, PublishAction::Skip), (99, PublishAction::Keep)],
            &mut count
        )),
        ErrorKind::InvalidInput
    );
    for bad in ["", ".", "..", "x/y", ".tetituts-1", "a:b", "con"] {
        assert_eq!(
            kind(receiver.publish_entries(
                &[
                    (0, PublishAction::Skip),
                    (1, PublishAction::Rename(bad.into()))
                ],
                &mut count
            )),
            ErrorKind::InvalidInput,
            "{bad:?}"
        );
    }
    assert_eq!(authorized, 0);
    assert_eq!(receiver.pending(), vec![0, 1]);
    assert!(receiver.outcomes().is_empty());
    assert_eq!(names(&path).len(), 1); // Staging only
                                       // Whole-transfer publication remains available because
                                       // nothing was published.
    receiver.publish("whole").unwrap();
    assert_eq!(
        receiver.publish_entries(&[], ok).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(names(&path), vec!["whole"]);

    // Reject incomplete or failed transfers.
    let offer = manifest(&[("f", EntryKind::File, 4)]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b"data")], 4).unwrap();
    assert_eq!(
        receiver.publish_entries(&[], ok).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(receiver
        .write_chunk(receiver.position().unwrap(), b"fail")
        .is_err());
    assert_eq!(
        receiver.publish_entries(&[], ok).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(names(&path), vec!["whole"]);
}

#[test]
fn actions_for_final_entries_are_ignored_and_rename_is_recorded() {
    let (_temporary, path) = destination();
    let offer = manifest(&[("a", EntryKind::File, 0), ("b", EntryKind::File, 0)]);
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b""), hash(b"")], 0).unwrap();
    receiver
        .publish_entries(&[(0, PublishAction::Rename("a2".into()))], ok)
        .unwrap();
    let again = receiver
        .publish_entries(&[(0, PublishAction::Skip), (1, PublishAction::Skip)], ok)
        .unwrap();
    assert_eq!(again, vec![]);
    assert_eq!(names(&path), vec!["a2", "b"]);
    assert_eq!(
        receiver.outcomes()[0],
        (
            0,
            PublishOutcome::Published {
                renamed: Some("a2".into())
            }
        )
    );
}

#[test]
fn publishes_ten_thousand_top_level_entries_at_once() {
    let (_temporary, path) = destination();
    let entries: Vec<ManifestEntry> = (0..MAX_ENTRIES)
        .map(|index| ManifestEntry {
            path: format!("f{index:05}"),
            kind: EntryKind::File,
            size: 0,
        })
        .collect();
    let offer = validate(entries).unwrap();
    let mut receiver = Receiver::begin(&path, offer, vec![hash(b""); MAX_ENTRIES], 0).unwrap();
    let mut processed = 0;
    let results = receiver
        .publish_with_progress(&[], ok, |count| {
            processed += 1;
            assert_eq!(count, processed);
        })
        .unwrap();
    assert_eq!(processed as usize, MAX_ENTRIES);
    assert_eq!(results.len(), MAX_ENTRIES);
    assert!(results
        .iter()
        .all(|(_, outcome)| *outcome == PublishOutcome::Published { renamed: None }));
    assert!(receiver.pending().is_empty());
    assert_eq!(fs::read_dir(&path).unwrap().count(), MAX_ENTRIES);
    assert_no_staging(&path);
}

#[cfg(unix)]
#[test]
fn prepares_receive_directories() {
    use std::os::unix::fs::PermissionsExt;
    let (_temporary, path) = destination();
    let set = |p: &Path, mode| fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;

    let private = path.join("private");
    fs::create_dir(&private).unwrap();
    set(&private, 0o700);
    assert_eq!(prepare_receive_dir(&private).unwrap(), private);

    let shared = path.join("shared");
    fs::create_dir(&shared).unwrap();
    set(&shared, 0o775);
    let prepared = prepare_receive_dir(&shared).unwrap();
    assert_eq!(prepared, shared.join("Tetituts"));
    assert_eq!(mode(&prepared), 0o700);
    let offer = manifest(&[("hello", EntryKind::File, 0)]);
    let mut receiver = Receiver::begin(&prepared, offer, vec![hash(b"")], 0).unwrap();
    receiver.publish_entries(&[], ok).unwrap();
    assert!(prepared.join("hello").exists());
    assert_no_staging(&prepared);
    // Reuse an owned directory and tighten loose permissions.
    set(&prepared, 0o755);
    assert_eq!(prepare_receive_dir(&shared).unwrap(), prepared);
    assert_eq!(mode(&prepared), 0o700);
    // Canonicalize a path through a symlink.
    let link = path.join("link");
    symlink(&private, &link).unwrap();
    assert_eq!(prepare_receive_dir(&link).unwrap(), private);

    let trapped = path.join("trapped");
    fs::create_dir(&trapped).unwrap();
    set(&trapped, 0o775);
    symlink(&private, trapped.join("Tetituts")).unwrap();
    assert_eq!(
        prepare_receive_dir(&trapped).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    let filed = path.join("filed");
    fs::create_dir(&filed).unwrap();
    set(&filed, 0o775);
    fs::write(filed.join("Tetituts"), b"x").unwrap();
    assert!(prepare_receive_dir(&filed).is_err());
    assert!(prepare_receive_dir(&path.join("missing")).is_err());
    assert!(prepare_receive_dir(&filed.join("Tetituts")).is_err());
}

fn key(n: u8) -> [u8; 16] {
    [n; 16]
}

#[cfg(unix)]
#[test]
fn cache_open_clears_leftovers_and_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let (_temporary, path) = destination();
    let dir = path.join("cache");
    fs::create_dir_all(dir.join("old/sub")).unwrap();
    fs::write(dir.join("old/sub/file"), b"x").unwrap();
    fs::write(dir.join("loose"), b"x").unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    let cache = Cache::open(&dir, 100).unwrap();
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(cache.usage(), 0);
    // Create a new directory with missing parents using mode 0700.
    let deep = path.join("x/y/cache2");
    Cache::open(&deep, 1).unwrap();
    assert_eq!(
        fs::metadata(&deep).unwrap().permissions().mode() & 0o777,
        0o700
    );
    // Reject symlinks.
    let outside = path.join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, path.join("cache-link")).unwrap();
    assert!(Cache::open(&path.join("cache-link"), 1).is_err());
}

#[test]
fn cache_reserve_directory_works_as_receive_destination() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    let (_temporary, path) = destination();
    let mut cache = Cache::open(&path.join("cache"), 100).unwrap();
    let now = Instant::now();
    let dir = cache.reserve(key(1), 10, now).unwrap();
    assert_eq!(dir, cache.path(key(1)).unwrap());
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        cache.reserve(key(1), 1, now).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    let offer = manifest(&[("clip.txt", EntryKind::File, 2)]);
    let mut receiver = Receiver::begin(&dir, offer, vec![hash(b"hi")], 2).unwrap();
    feed(&mut receiver, &[b"hi"]);
    receiver.publish_entries(&[], ok).unwrap();
    assert_eq!(fs::read(dir.join("clip.txt")).unwrap(), b"hi");
    assert_no_staging(&dir);
    drop(receiver);
    cache.revoke(key(1)).unwrap();
    assert!(!dir.exists());
}

#[test]
fn cache_grace_period_and_age_limits() {
    let (_temporary, path) = destination();
    let mut cache = Cache::open(&path.join("cache"), 100).unwrap();
    let t0 = Instant::now();
    let secs = Duration::from_secs;
    let dir = cache.reserve(key(1), 60, t0).unwrap();
    cache.release(key(1), t0 + secs(100));
    // Reserving another 60 bytes requires evicting key(1).
    let blocked = cache.reserve(key(2), 60, t0 + secs(100) + secs(599));
    assert_eq!(blocked.unwrap_err().kind(), ErrorKind::QuotaExceeded);
    assert!(cache.contains(key(1)) && dir.exists());
    cache.sweep(t0 + secs(100) + secs(599)).unwrap();
    assert!(cache.contains(key(1)));
    // Without quota pressure, keep entries younger than 24 hours past their grace period.
    cache.sweep(t0 + secs(100) + secs(601)).unwrap();
    assert!(cache.contains(key(1)));
    // Quota pressure triggers eviction after the grace period.
    cache
        .reserve(key(2), 60, t0 + secs(100) + secs(601))
        .unwrap();
    assert!(!cache.contains(key(1)) && !dir.exists());
    assert_eq!(cache.usage(), 60);

    // Remove a released entry older than 24 hours whose grace period has ended.
    cache.release(key(2), t0 + secs(1000));
    let created = t0 + secs(701);
    cache.sweep(created + CACHE_MAX_AGE).unwrap();
    assert!(cache.contains(key(2)));
    cache.sweep(created + CACHE_MAX_AGE + secs(1)).unwrap();
    assert!(!cache.contains(key(2)));

    // The absolute age limit also applies to referenced entries.
    let held = cache.reserve(key(3), 10, t0).unwrap();
    cache.sweep(t0 + CACHE_MAX_AGE).unwrap();
    assert!(cache.contains(key(3)));
    cache.sweep(t0 + CACHE_MAX_AGE + secs(1)).unwrap();
    assert!(!cache.contains(key(3)) && !held.exists());
}

#[test]
fn cache_quota_evicts_oldest_released_only() {
    let (_temporary, path) = destination();
    let mut cache = Cache::open(&path.join("cache"), 100).unwrap();
    let t0 = Instant::now();
    let secs = Duration::from_secs;
    cache.reserve(key(1), 40, t0).unwrap();
    cache.reserve(key(2), 40, t0 + secs(1)).unwrap();
    assert_eq!(
        cache.reserve(key(9), 101, t0).unwrap_err().kind(),
        ErrorKind::QuotaExceeded
    );
    // Protect referenced entries and those within their grace period from quota eviction.
    assert_eq!(
        cache
            .reserve(key(3), 40, t0 + secs(5))
            .unwrap_err()
            .to_string(),
        "cache quota exceeded"
    );
    cache.release(key(2), t0 + secs(10));
    cache.release(key(1), t0 + secs(20));
    let later = t0 + secs(20) + CACHE_GRACE;
    // The grace period for key(2) ends first, but key(1) is older and goes first.
    cache.reserve(key(3), 40, later).unwrap();
    assert!(!cache.contains(key(1)));
    assert!(cache.contains(key(2)) && cache.contains(key(3)));
    assert_eq!(cache.usage(), 80);
    // Freeing 50 bytes also evicts key(2). The reference keeps key(3) alive.
    cache.reserve(key(4), 50, later).unwrap();
    assert!(!cache.contains(key(2)) && cache.contains(key(3)));
    assert_eq!(cache.usage(), 90);
    // Reject an oversized reservation even after all candidates are evicted. Keep referenced
    // entries intact.
    assert!(cache.reserve(key(5), 61, later).is_err());
    assert!(cache.contains(key(3)) && cache.contains(key(4)));
}

#[test]
fn cache_revoke_and_retain() {
    let (_temporary, path) = destination();
    let mut cache = Cache::open(&path.join("cache"), 100).unwrap();
    let t0 = Instant::now();
    let secs = Duration::from_secs;
    let dir = cache.reserve(key(1), 10, t0).unwrap();
    fs::write(dir.join("f"), b"x").unwrap();
    cache.release(key(1), t0);
    cache.revoke(key(1)).unwrap();
    assert!(!cache.contains(key(1)) && !dir.exists());
    assert_eq!(cache.usage(), 0);
    assert!(cache.path(key(1)).is_none());
    cache.revoke(key(1)).unwrap();

    // Retain cancels release and prevents quota eviction.
    let dir = cache.reserve(key(2), 100, t0).unwrap();
    cache.release(key(2), t0);
    cache.retain(key(2));
    let later = t0 + secs(5000);
    assert!(cache.reserve(key(3), 1, later).is_err());
    assert!(cache.contains(key(2)) && dir.exists());
    // A new release starts a fresh grace period.
    cache.release(key(2), later);
    assert!(cache.reserve(key(3), 1, later + secs(599)).is_err());
    cache.reserve(key(3), 1, later + secs(600)).unwrap();
    assert!(!cache.contains(key(2)));
}
