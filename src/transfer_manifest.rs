//! Conservative, platform-independent validation for incoming file manifests.
//!
//! Paths use `/` separators and are interpreted as relative components only. This
//! module validates metadata; callers must still create files safely (for example,
//! with no-follow semantics) because validation does not eliminate filesystem races.
//! Unicode normalization and native filesystem alias rules are not normalized here;
//! T01 integration must use an exclusive, confined staging directory and reject any
//! destination-side collision discovered during creation.

use std::collections::{HashMap, HashSet};

pub const MAX_ENTRIES: usize = 10_000;
pub const MAX_DEPTH: usize = 32;
pub const MAX_PATH_BYTES: usize = 4_096;
pub const MAX_TOTAL_PATH_BYTES: usize = 1 << 20;
pub const MAX_COMPONENT_BYTES: usize = 255;
pub const MAX_FILE_BYTES: u64 = 1 << 40; // 1 TiB
pub const MAX_TOTAL_BYTES: u64 = 1 << 42; // 4 TiB

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    /// Relative path using `/`, with no leading or trailing separator.
    pub path: String,
    pub kind: EntryKind,
    /// Directories must have size zero. Empty files are represented with size zero.
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedManifest {
    entries: Vec<ManifestEntry>,
    total_file_bytes: u64,
}

impl ValidatedManifest {
    pub fn entries(&self) -> &[ManifestEntry] {
        &self.entries
    }
    pub fn total_file_bytes(&self) -> u64 {
        self.total_file_bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    TooManyEntries,
    InvalidPath(String),
    TooDeep(String),
    PathTooLong,
    TotalPathBytesTooLarge,
    ComponentTooLong(String),
    InvalidName(String),
    ReservedName(String),
    Collision(String),
    FileAsParent(String),
    DirectoryHasSize(String),
    FileTooLarge(String),
    TotalTooLarge,
}

/// Validate the complete manifest before any destination filesystem operation.
pub fn validate(entries: Vec<ManifestEntry>) -> Result<ValidatedManifest, ManifestError> {
    if entries.len() > MAX_ENTRIES {
        return Err(ManifestError::TooManyEntries);
    }
    let mut folded_paths = HashMap::<String, EntryKind>::new();
    let mut prefix_spelling = HashMap::<String, String>::new();
    let mut parent_prefixes = HashSet::<String>::new();
    let mut total = 0u64;
    let mut path_bytes = 0usize;

    for entry in &entries {
        if entry.path.len() > MAX_PATH_BYTES {
            return Err(ManifestError::PathTooLong);
        }
        path_bytes = path_bytes
            .checked_add(entry.path.len())
            .ok_or(ManifestError::TotalPathBytesTooLarge)?;
        if path_bytes > MAX_TOTAL_PATH_BYTES {
            return Err(ManifestError::TotalPathBytesTooLarge);
        }
        let parts: Vec<&str> = entry.path.split('/').collect();
        if entry.path.is_empty()
            || entry.path.starts_with('/')
            || entry.path.ends_with('/')
            || entry.path.contains('\\')
            || entry.path.contains(':')
            || parts
                .iter()
                .any(|p| *p == "." || *p == ".." || p.is_empty())
        {
            return Err(ManifestError::InvalidPath(entry.path.clone()));
        }
        if parts.len() > MAX_DEPTH {
            return Err(ManifestError::TooDeep(entry.path.clone()));
        }
        let mut prefix = String::new();
        let mut folded_prefix = String::new();
        for (index, component) in parts.iter().enumerate() {
            if component.len() > MAX_COMPONENT_BYTES {
                return Err(ManifestError::ComponentTooLong(entry.path.clone()));
            }
            validate_component(component, &entry.path)?;
            if !prefix.is_empty() {
                prefix.push('/');
                folded_prefix.push('/');
            }
            prefix.push_str(component);
            folded_prefix.push_str(&component.to_lowercase());
            if let Some(existing) = prefix_spelling.get(&folded_prefix) {
                if existing != &prefix {
                    if index + 1 < parts.len()
                        && folded_paths.get(&folded_prefix) == Some(&EntryKind::File)
                    {
                        return Err(ManifestError::FileAsParent(prefix));
                    }
                    if index + 1 == parts.len()
                        && entry.kind == EntryKind::File
                        && parent_prefixes.contains(&folded_prefix)
                    {
                        return Err(ManifestError::FileAsParent(prefix));
                    }
                    return Err(ManifestError::Collision(entry.path.clone()));
                }
            } else {
                prefix_spelling.insert(folded_prefix.clone(), prefix.clone());
            }
            if index + 1 < parts.len() {
                parent_prefixes.insert(folded_prefix.clone());
            }
        }
        if entry.kind == EntryKind::Directory && entry.size != 0 {
            return Err(ManifestError::DirectoryHasSize(entry.path.clone()));
        }
        if entry.kind == EntryKind::File {
            if entry.size > MAX_FILE_BYTES {
                return Err(ManifestError::FileTooLarge(entry.path.clone()));
            }
            total = total
                .checked_add(entry.size)
                .ok_or(ManifestError::TotalTooLarge)?;
            if total > MAX_TOTAL_BYTES {
                return Err(ManifestError::TotalTooLarge);
            }
        }
        if folded_paths.contains_key(&folded_prefix) {
            return Err(ManifestError::Collision(entry.path.clone()));
        }
        folded_paths.insert(folded_prefix, entry.kind);
    }

    for entry in &entries {
        let mut parent = String::new();
        let parts: Vec<&str> = entry.path.split('/').collect();
        for component in &parts[..parts.len() - 1] {
            if !parent.is_empty() {
                parent.push('/');
            }
            parent.push_str(&component.to_lowercase());
            if folded_paths.get(&parent) == Some(&EntryKind::File) {
                return Err(ManifestError::FileAsParent(parent));
            }
        }
    }
    Ok(ValidatedManifest {
        entries,
        total_file_bytes: total,
    })
}

fn validate_component(component: &str, path: &str) -> Result<(), ManifestError> {
    if component.is_empty()
        || component.ends_with('.')
        || component.ends_with(' ')
        || component
            .chars()
            .any(|c| c.is_control() || "<>\"|?*".contains(c))
    {
        return Err(ManifestError::InvalidName(path.to_owned()));
    }
    // Windows device names remain reserved with extensions and in any letter case.
    let stem = component
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches([' ', '.'])
        .to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let superscript_numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| matches!(c, '¹' | '²' | '³')))
    };
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || numbered("COM")
        || numbered("LPT")
        || superscript_numbered("COM")
        || superscript_numbered("LPT")
    {
        return Err(ManifestError::ReservedName(path.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(path: &str, size: u64) -> ManifestEntry {
        ManifestEntry {
            path: path.into(),
            kind: EntryKind::File,
            size,
        }
    }
    fn dir(path: &str) -> ManifestEntry {
        ManifestEntry {
            path: path.into(),
            kind: EntryKind::Directory,
            size: 0,
        }
    }

    #[test]
    fn accepts_empty_nested_unicode_and_explicit_directories() {
        let m = validate(vec![
            dir("photos"),
            dir("photos/日本語"),
            file("photos/日本語/猫.txt", 0),
        ])
        .unwrap();
        assert_eq!(m.total_file_bytes(), 0);
        assert_eq!(m.entries().len(), 3);
    }

    #[test]
    fn rejects_traversal_absolute_and_bad_components() {
        for path in [
            "../x",
            "a/../../x",
            "/root",
            "C:/x",
            "a\\b",
            "a//b",
            "a/.",
            "a/..",
            "a.",
            "a ",
            "bad?name",
        ] {
            assert!(
                matches!(
                    validate(vec![file(path, 0)]),
                    Err(ManifestError::InvalidPath(_) | ManifestError::InvalidName(_))
                ),
                "{path}"
            );
        }
    }

    #[test]
    fn rejects_windows_reserved_names_and_collisions() {
        for path in [
            "CON",
            "nul.txt",
            "COM1.log",
            "LPT9",
            "COM¹",
            "LPT².txt",
            "COM³",
        ] {
            assert!(matches!(
                validate(vec![file(path, 0)]),
                Err(ManifestError::ReservedName(_))
            ));
        }
        assert!(matches!(
            validate(vec![file("Readme", 0), file("README", 0)]),
            Err(ManifestError::Collision(_))
        ));
        assert!(matches!(
            validate(vec![file("node", 0), file("node/child", 0)]),
            Err(ManifestError::FileAsParent(_))
        ));
        assert!(matches!(
            validate(vec![file("Node", 0), file("node/child", 0)]),
            Err(ManifestError::FileAsParent(_))
        ));
        assert!(matches!(
            validate(vec![file("node/child", 0), file("Node", 0)]),
            Err(ManifestError::FileAsParent(_))
        ));
        assert!(matches!(
            validate(vec![file("Foo/a", 0), file("foo/b", 0)]),
            Err(ManifestError::Collision(_))
        ));
        assert!(validate(vec![file("Foo/a", 0), file("Foo/b", 0)]).is_ok());
        assert!(matches!(
            validate(vec![file("x", 0), dir("x")]),
            Err(ManifestError::Collision(_))
        ));
    }

    #[test]
    fn enforces_count_depth_and_size_boundaries() {
        assert!(validate(vec![file("x", MAX_FILE_BYTES)]).is_ok());
        assert!(matches!(
            validate(vec![file("x", MAX_FILE_BYTES + 1)]),
            Err(ManifestError::FileTooLarge(_))
        ));
        let at_total = (0..4)
            .map(|i| file(&format!("f{i}"), MAX_FILE_BYTES))
            .collect();
        assert!(validate(at_total).is_ok());
        let over_total = (0..4)
            .map(|i| file(&format!("f{i}"), MAX_FILE_BYTES))
            .chain([file("extra", 1)])
            .collect();
        assert!(matches!(
            validate(over_total),
            Err(ManifestError::TotalTooLarge)
        ));
        let deep = (0..MAX_DEPTH).map(|_| "d").collect::<Vec<_>>().join("/");
        assert!(validate(vec![file(&deep, 0)]).is_ok());
        let too_deep = format!("{deep}/x");
        assert!(matches!(
            validate(vec![file(&too_deep, 0)]),
            Err(ManifestError::TooDeep(_))
        ));
        assert!(matches!(
            validate(vec![file(&"x".repeat(MAX_COMPONENT_BYTES + 1), 0)]),
            Err(ManifestError::ComponentTooLong(_))
        ));
        assert!(matches!(
            validate(vec![file(
                &format!("{}/x", "x".repeat(MAX_PATH_BYTES - 1)),
                0
            )]),
            Err(ManifestError::PathTooLong)
        ));
        let long_tail = (0..15)
            .map(|_| "x".repeat(MAX_COMPONENT_BYTES))
            .collect::<Vec<_>>()
            .join("/");
        let paths = (0..280)
            .map(|i| file(&format!("f{i}/{long_tail}"), 0))
            .collect();
        assert!(matches!(
            validate(paths),
            Err(ManifestError::TotalPathBytesTooLarge)
        ));
        let many = (0..=MAX_ENTRIES)
            .map(|i| file(&format!("f{i}"), 0))
            .collect();
        assert_eq!(validate(many), Err(ManifestError::TooManyEntries));
    }
}
