//! Persistent anti-rollback high-water mark for the multi-hop directory.
//!
//! iOS has no long-lived daemon to hold the highest trusted directory
//! `generation` in memory (the way `mullvad-daemon` does), so each tunnel
//! connect is effectively a cold start. To keep the rollback gate
//! meaningful across connects, the FFI persists the high-water mark in a
//! small file inside the App Group container (path supplied by Swift).
//!
//! The mark is a [`Floor`]: the generation of the newest directory a connect
//! took, and the generations of the server and multi-hop root anchors it
//! verified under. It binds a read under those anchors alone, so a rotation
//! of either one releases a mark a retired key could have inflated, the way
//! it releases the floor of the `/v3` route. A file of an earlier build holds
//! a bare decimal generation; the first read pins it to the anchors held
//! then, and saves it so.
//!
//! Reads default to no mark (gate disabled) on any error, so a missing or
//! corrupt file degrades to "first connect" rather than bricking the tunnel.
//! A raise is a merge under the cross-process lock of [`FileStore`], whose
//! write is atomic (temp file + rename): the app and its extension raising
//! at once never drop each other's mark, and a crash mid-write cannot leave
//! a torn value.
//!
//! Threat model: the file is NOT authenticated. Its integrity rests on the
//! App Group container sandbox (unreachable by other apps on a non-jailbroken
//! device). The gate is defense-in-depth on top of the signature + root-cert
//! verification, which always runs regardless of this file; a tampered file
//! can at worst revert the gate to an earlier-but-still-signature-verified
//! directory, never accept an unsigned or unrooted one.

use std::path::Path;

use warren_product_env::followed::{AnchorStore as _, FileStore, Floor};

/// The mark the text of the file holds, a bare generation of an earlier
/// build being taken under `anchors_now`; `None` for any other text.
fn parse_mark(text: &str, anchors_now: &[u64]) -> Option<Floor> {
    Floor::parse(text).or_else(|| {
        text.trim()
            .parse::<u64>()
            .ok()
            .map(|generation| Floor::new(anchors_now.to_vec(), generation))
    })
}

/// Read the persisted high-water mark. Returns a mark of generation `0`
/// (gate disabled) when the file is absent, unreadable, or does not parse,
/// so a fresh install or a corrupt file falls back to "trust the first
/// directory". A bare generation of an earlier build is taken under
/// `anchors_now`, and saved so the first time it is read: pinned to the
/// anchors of that read, it is released by the next rotation, never taken
/// again under the anchors a later read holds.
pub fn read_high_water(path: &Path, anchors_now: &[u64]) -> Floor {
    let store = FileStore::at(path.to_path_buf());
    let saved = store.load();
    if let Some(mark) = saved.as_deref().and_then(Floor::parse) {
        return mark;
    }
    if saved.is_none() {
        return Floor::new(Vec::new(), 0);
    }
    // A bare generation: pinned under the lock, so a mark another process
    // wrote meanwhile is read rather than overwritten.
    let mut mark = None;
    store.update(&mut |saved| {
        let text = saved?;
        let read = parse_mark(&text, anchors_now)?;
        let pinned = read.text();
        mark = Some(read);
        (text != pinned).then_some(pinned)
    });
    mark.unwrap_or_else(|| Floor::new(Vec::new(), 0))
}

/// Merge `mark` into the persisted high-water mark: of the two, the one
/// taken under the newest anchors, and of two under the same anchors the
/// higher (monotonic; a raise never lowers the mark of its anchors). The
/// merge runs under the lock every tunnel process takes, so a raise by one
/// never drops a higher mark another saved in between. A bare generation of
/// an earlier build is taken under the anchors of `mark`. Best-effort: a
/// write failure is logged and ignored, since the gate still held for this
/// connect via the in-memory value.
pub fn raise_high_water(path: &Path, mark: Floor) {
    FileStore::at(path.to_path_buf()).update(&mut |saved| {
        let kept = saved
            .as_deref()
            .and_then(|text| parse_mark(text, mark.anchors()));
        let raised = kept.map_or(mark.clone(), |kept| kept.raised(mark.clone()));
        let text = raised.text();
        (saved.as_deref() != Some(text.as_str())).then_some(text)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = dir.path().join("warren-mh-gen.txt");
        (dir, path)
    }

    #[test]
    fn read_missing_file_is_zero() {
        let (_dir, path) = file();
        assert_eq!(read_high_water(&path, &[1, 1]).under(&[1, 1]), 0);
    }

    #[test]
    fn raise_then_read_round_trips_and_is_monotonic() {
        let (_dir, path) = file();

        raise_high_water(&path, Floor::new(vec![1, 1], 7));
        assert_eq!(read_high_water(&path, &[1, 1]), Floor::new(vec![1, 1], 7));

        // A lower generation must not lower the mark.
        raise_high_water(&path, Floor::new(vec![1, 1], 3));
        assert_eq!(read_high_water(&path, &[1, 1]).under(&[1, 1]), 7);

        // A higher generation raises it.
        raise_high_water(&path, Floor::new(vec![1, 1], 12));
        assert_eq!(read_high_water(&path, &[1, 1]).under(&[1, 1]), 12);
    }

    #[test]
    fn corrupt_file_reads_as_zero() {
        let (_dir, path) = file();
        std::fs::write(&path, "not-a-number").expect("written");
        assert_eq!(read_high_water(&path, &[1, 1]).under(&[1, 1]), 0);
    }

    #[test]
    fn a_bare_generation_of_an_earlier_build_binds_under_the_anchors_held_now() {
        let (_dir, path) = file();
        std::fs::write(&path, "9").expect("written");

        assert_eq!(read_high_water(&path, &[2, 1]), Floor::new(vec![2, 1], 9));
        assert_eq!(read_high_water(&path, &[2, 1]).under(&[2, 1]), 9);
    }

    #[test]
    fn a_bare_generation_of_an_earlier_build_is_released_by_the_next_rotation() {
        // The mark an earlier build saved, possibly inflated by a key the
        // operator then retires.
        let (_dir, path) = file();
        std::fs::write(&path, "40").expect("written");
        assert_eq!(read_high_water(&path, &[1, 1]).under(&[1, 1]), 40);

        // The multi-hop root moved to generation 2.
        assert_eq!(read_high_water(&path, &[1, 2]).under(&[1, 2]), 0);
    }

    #[test]
    fn a_raise_that_changes_no_generation_still_pins_a_bare_mark() {
        let (_dir, path) = file();
        std::fs::write(&path, "40").expect("written");

        raise_high_water(&path, Floor::new(vec![1, 1], 40));

        assert_eq!(read_high_water(&path, &[1, 2]).under(&[1, 2]), 0);
    }

    #[test]
    fn a_mark_saved_under_a_retired_root_binds_no_more_after_the_rotation() {
        let (_dir, path) = file();
        raise_high_water(&path, Floor::new(vec![1, 1], 40));

        // The multi-hop root moved to generation 2.
        assert_eq!(read_high_water(&path, &[1, 2]).under(&[1, 2]), 0);

        // The first directory taken under the new root replaces the mark,
        // although its generation is lower.
        raise_high_water(&path, Floor::new(vec![1, 2], 5));
        assert_eq!(read_high_water(&path, &[1, 2]), Floor::new(vec![1, 2], 5));
    }

    #[test]
    fn a_raise_under_a_retired_root_never_lowers_the_mark_of_the_new_one() {
        // A process behind on the root (the app, while the extension followed
        // the chain) raises its own copy of the mark after the other.
        let (_dir, path) = file();
        raise_high_water(&path, Floor::new(vec![1, 2], 5));
        raise_high_water(&path, Floor::new(vec![1, 1], 40));

        assert_eq!(read_high_water(&path, &[1, 2]), Floor::new(vec![1, 2], 5));
    }
}
