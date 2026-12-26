//! View modes for a single directory pane.

use serde::{Deserialize, Serialize};

/// Presentation used by one pane to display the current directory listing.
/// The dual-pane layout is a tab-level arrangement of two panes, each using
/// one of these three view kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ViewKind {
    #[default]
    Grid,
    List,
    Compact,
}

impl ViewKind {
    pub const ALL: [Self; 3] = [Self::Grid, Self::List, Self::Compact];

    pub fn label(self) -> &'static str {
        match self {
            Self::Grid => "Grid",
            Self::List => "List",
            Self::Compact => "Compact",
        }
    }

    /// Symbolic icon name following the system icon theme naming convention.
    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Grid => "view-grid-symbolic",
            Self::List => "view-list-symbolic",
            Self::Compact => "view-continuous-symbolic",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.label().eq_ignore_ascii_case(label))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_kind_labels_roundtrip() {
        for kind in ViewKind::ALL {
            assert_eq!(ViewKind::from_label(kind.label()), Some(kind));
        }
        assert_eq!(ViewKind::from_label("unknown"), None);
        assert_eq!(ViewKind::default(), ViewKind::Grid);
    }
}
