//! Navigation logic for HyprFiles: back/forward history, sidebar places and
//! quick in-directory name filtering. Contains no GTK code.

pub mod filter;
pub mod history;
pub mod places;

pub use filter::{NameFilter, filter_entries};
pub use history::History;
pub use places::{Place, PlaceKind, standard_places};
