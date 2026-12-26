//! Incremental in-directory name filter (Ctrl+F).

use hyprfiles_core::FileEntry;

/// Case (in)sensitive substring filter over entry names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameFilter {
    pub query: String,
    pub case_sensitive: bool,
}

impl NameFilter {
    pub fn new(query: impl Into<String>, case_sensitive: bool) -> Self {
        Self {
            query: query.into(),
            case_sensitive,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.query.trim().is_empty()
    }

    pub fn matches(&self, name: &str) -> bool {
        let query = self.query.trim();
        if query.is_empty() {
            return true;
        }
        if self.case_sensitive {
            name.contains(query)
        } else {
            name.to_lowercase().contains(&query.to_lowercase())
        }
    }
}

/// Clone entries whose name matches the filter (all entries for an empty query).
pub fn filter_entries(entries: &[FileEntry], filter: &NameFilter) -> Vec<FileEntry> {
    entries
        .iter()
        .filter(|entry| filter.matches(&entry.name))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyprfiles_core::{FileKind, Location};

    fn entry(name: &str) -> FileEntry {
        FileEntry {
            location: Location::from_path("/tmp").join(name),
            name: name.to_string(),
            is_dir: false,
            is_symlink: false,
            symlink_target: None,
            is_broken_symlink: false,
            is_hidden: false,
            size: None,
            modified: None,
            mode: None,
            kind: FileKind::Other,
            content_type: None,
            is_executable: false,
        }
    }

    #[test]
    fn substring_filter() {
        let items = vec![entry("Report.pdf"), entry("notes.txt"), entry("photo.png")];
        let filter = NameFilter::new("re", false);
        let found: Vec<String> = filter_entries(&items, &filter)
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(found, vec!["Report.pdf"]);
        assert!(NameFilter::new("  ", true).is_empty());
        assert_eq!(filter_entries(&items, &NameFilter::new("", false)).len(), 3);
    }

    #[test]
    fn case_sensitive_mode() {
        let filter = NameFilter::new("Report", true);
        assert!(filter.matches("Report.pdf"));
        assert!(!filter.matches("report.pdf"));
        assert!(NameFilter::new("report", false).matches("Report.pdf"));
    }
}
