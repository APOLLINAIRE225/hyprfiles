//! Sidebar places derived from XDG user directories and GIO special locations.

use glib::UserDirectory;
use hyprfiles_core::Location;
use std::path::{Path, PathBuf};

/// Category of a sidebar place, useful for styling and context actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceKind {
    Home,
    Xdg,
    Trash,
    Recent,
    Root,
}

/// One entry in the sidebar's "Places" section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub id: &'static str,
    pub label: String,
    pub icon_name: &'static str,
    pub location: Location,
    pub kind: PlaceKind,
}

struct XdgPlace {
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    dir: UserDirectory,
    fallback: &'static str,
}

const XDG_PLACES: &[XdgPlace] = &[
    XdgPlace {
        id: "desktop",
        label: "Desktop",
        icon: "user-desktop",
        dir: UserDirectory::Desktop,
        fallback: "Desktop",
    },
    XdgPlace {
        id: "documents",
        label: "Documents",
        icon: "folder-documents",
        dir: UserDirectory::Documents,
        fallback: "Documents",
    },
    XdgPlace {
        id: "downloads",
        label: "Downloads",
        icon: "folder-download",
        dir: UserDirectory::Downloads,
        fallback: "Downloads",
    },
    XdgPlace {
        id: "music",
        label: "Music",
        icon: "folder-music",
        dir: UserDirectory::Music,
        fallback: "Music",
    },
    XdgPlace {
        id: "pictures",
        label: "Pictures",
        icon: "folder-pictures",
        dir: UserDirectory::Pictures,
        fallback: "Pictures",
    },
    XdgPlace {
        id: "videos",
        label: "Videos",
        icon: "folder-videos",
        dir: UserDirectory::Videos,
        fallback: "Videos",
    },
];

/// Build the standard places list for the current user.
pub fn standard_places() -> Vec<Place> {
    let home = glib::home_dir();
    standard_places_with(&home, glib::user_special_dir)
}

fn standard_places_with(
    home: &Path,
    resolve: impl Fn(UserDirectory) -> Option<PathBuf>,
) -> Vec<Place> {
    let mut places = vec![Place {
        id: "home",
        label: "Home".to_string(),
        icon_name: "user-home",
        location: Location::from_path(home),
        kind: PlaceKind::Home,
    }];

    for spec in XDG_PLACES {
        let resolved = resolve(spec.dir).filter(|path| path.is_dir()).or_else(|| {
            let fallback = home.join(spec.fallback);
            fallback.is_dir().then_some(fallback)
        });
        if let Some(path) = resolved {
            // A custom XDG directory may point at $HOME itself; avoid duplicates.
            if path != home
                && places
                    .iter()
                    .all(|place| place.location.to_file_path().as_deref() != Some(path.as_path()))
            {
                places.push(Place {
                    id: spec.id,
                    label: spec.label.to_string(),
                    icon_name: spec.icon,
                    location: Location::from_path(&path),
                    kind: PlaceKind::Xdg,
                });
            }
        }
    }

    places.push(Place {
        id: "recent",
        label: "Recent".to_string(),
        icon_name: "document-open-recent",
        location: Location::recent(),
        kind: PlaceKind::Recent,
    });
    places.push(Place {
        id: "trash",
        label: "Trash".to_string(),
        icon_name: "user-trash",
        location: Location::trash(),
        kind: PlaceKind::Trash,
    });
    places.push(Place {
        id: "root",
        label: "File System".to_string(),
        icon_name: "drive-harddisk",
        location: Location::root(),
        kind: PlaceKind::Root,
    });
    places
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn standard_list_has_expected_core_entries() {
        let places = standard_places();
        let ids: Vec<&str> = places.iter().map(|p| p.id).collect();
        assert_eq!(ids[0], "home");
        assert!(ids.contains(&"recent"));
        assert!(ids.contains(&"trash"));
        assert!(ids.contains(&"root"));
        let unique: HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "place ids must be unique");
        let locations: HashSet<Location> = places.iter().map(|p| p.location.clone()).collect();
        assert_eq!(
            locations.len(),
            places.len(),
            "place locations must be unique"
        );
    }

    #[test]
    fn xdg_resolution_skips_missing_and_duplicate_home() {
        let home = PathBuf::from("/home/tester");
        let places = standard_places_with(&home, |dir| match dir {
            UserDirectory::Desktop => Some(home.clone()),
            UserDirectory::Documents => Some(PathBuf::from("/mnt/docs")),
            _ => None,
        });
        // None of the fallback directories exist under the fake home, so only
        // explicitly resolved XDG directories can appear.
        let ids: Vec<&str> = places.iter().map(|p| p.id).collect();
        assert!(!ids.contains(&"desktop"), "home must not be duplicated");
        // /mnt/docs only exists if the host has it; check the pure logic when present.
        if Path::new("/mnt/docs").is_dir() {
            assert!(ids.contains(&"documents"));
        } else {
            assert!(!ids.contains(&"documents"));
        }
    }
}
