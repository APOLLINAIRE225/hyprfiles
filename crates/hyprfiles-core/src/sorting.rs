//! Sorting rules shared by every view.

use crate::entry::{FileEntry, FileKind};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Column or attribute used for ordering directory entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SortKey {
    #[default]
    Name,
    Size,
    Type,
    Modified,
    Permissions,
}

impl SortKey {
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Type => "Type",
            Self::Modified => "Modified",
            Self::Permissions => "Permissions",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SortOrder {
    #[default]
    Ascending,
    Descending,
}

impl SortOrder {
    pub fn reversed(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }
}

/// Full sort configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortSpec {
    pub key: SortKey,
    pub order: SortOrder,
    pub folders_first: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            order: SortOrder::Ascending,
            folders_first: true,
        }
    }
}

fn kind_rank(kind: FileKind) -> u8 {
    match kind {
        FileKind::Directory => 0,
        FileKind::Image => 1,
        FileKind::Text => 2,
        FileKind::Code => 3,
        FileKind::Audio => 4,
        FileKind::Video => 5,
        FileKind::Pdf => 6,
        FileKind::Archive => 7,
        FileKind::Document => 8,
        FileKind::Executable => 9,
        FileKind::Font => 10,
        FileKind::Other => 11,
    }
}

fn compare_key(a: &FileEntry, b: &FileEntry, key: SortKey) -> Ordering {
    match key {
        SortKey::Name => a
            .name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name)),
        SortKey::Size => a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)),
        SortKey::Type => kind_rank(a.kind).cmp(&kind_rank(b.kind)).then_with(|| {
            a.type_label()
                .to_lowercase()
                .cmp(&b.type_label().to_lowercase())
        }),
        SortKey::Modified => a
            .modified
            .unwrap_or(i64::MIN)
            .cmp(&b.modified.unwrap_or(i64::MIN)),
        SortKey::Permissions => a.mode.unwrap_or(0).cmp(&b.mode.unwrap_or(0)),
    }
}

/// Compare two entries according to `spec`. Folders first (when enabled) is
/// independent from the sort direction, matching common file manager behavior.
pub fn compare_entries(a: &FileEntry, b: &FileEntry, spec: &SortSpec) -> Ordering {
    if spec.folders_first && a.is_dir != b.is_dir {
        return if a.is_dir {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let ordering = compare_key(a, b, spec.key).then_with(|| compare_key(a, b, SortKey::Name));
    let ordering = match spec.order {
        SortOrder::Ascending => ordering,
        SortOrder::Descending => ordering.reverse(),
    };
    ordering.then_with(|| a.location.cmp(&b.location))
}

/// Sort entries in place.
pub fn sort_entries(entries: &mut [FileEntry], spec: &SortSpec) {
    entries.sort_by(|a, b| compare_entries(a, b, spec));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location::Location;

    fn entry(name: &str, is_dir: bool, size: u64, modified: i64) -> FileEntry {
        FileEntry {
            location: Location::from_path("/tmp").join(name),
            name: name.to_string(),
            is_dir,
            is_symlink: false,
            symlink_target: None,
            is_broken_symlink: false,
            is_hidden: false,
            size: Some(size),
            modified: Some(modified),
            mode: Some(if is_dir { 0o040755 } else { 0o100644 }),
            kind: if is_dir {
                FileKind::Directory
            } else {
                FileKind::Other
            },
            content_type: None,
            is_executable: false,
        }
    }

    #[test]
    fn folders_stay_first_in_both_orders() {
        let mut items = vec![
            entry("b.txt", false, 10, 2),
            entry("zdir", true, 0, 1),
            entry("a.txt", false, 30, 3),
            entry("adir", true, 0, 4),
        ];
        sort_entries(&mut items, &SortSpec::default());
        let names: Vec<&str> = items.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["adir", "zdir", "a.txt", "b.txt"]);

        let spec = SortSpec {
            key: SortKey::Name,
            order: SortOrder::Descending,
            folders_first: true,
        };
        sort_entries(&mut items, &spec);
        let names: Vec<&str> = items.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["zdir", "adir", "b.txt", "a.txt"]);
    }

    #[test]
    fn size_and_modified_sorting() {
        let mut items = vec![
            entry("a", false, 30, 1),
            entry("b", false, 10, 3),
            entry("c", false, 20, 2),
        ];
        let mut spec = SortSpec {
            key: SortKey::Size,
            order: SortOrder::Ascending,
            folders_first: false,
        };
        sort_entries(&mut items, &spec);
        assert_eq!(
            items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["b", "c", "a"]
        );
        spec.key = SortKey::Modified;
        spec.order = SortOrder::Descending;
        sort_entries(&mut items, &spec);
        assert_eq!(
            items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["b", "c", "a"]
        );
    }

    #[test]
    fn name_sort_is_case_insensitive_with_stable_tiebreak() {
        let mut items = vec![
            entry("Beta", false, 0, 0),
            entry("alpha", false, 0, 0),
            entry("Alpha", false, 0, 0),
        ];
        sort_entries(
            &mut items,
            &SortSpec {
                key: SortKey::Name,
                order: SortOrder::Ascending,
                folders_first: false,
            },
        );
        let names: Vec<&str> = items.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "alpha", "Beta"]);
    }
}
