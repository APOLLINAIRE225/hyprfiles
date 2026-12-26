//! Back/forward navigation history for one pane or tab.

use hyprfiles_core::Location;

const MAX_HISTORY: usize = 256;

/// Browser-like history. Navigating to a new location records the current
/// location in the back stack and clears the forward stack.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    back: Vec<Location>,
    current: Option<Location>,
    forward: Vec<Location>,
}

impl History {
    pub fn new(initial: Option<Location>) -> Self {
        Self {
            back: Vec::new(),
            current: initial,
            forward: Vec::new(),
        }
    }

    pub fn current(&self) -> Option<&Location> {
        self.current.as_ref()
    }

    /// Navigate to `location`. Navigating to the current location is a no-op
    /// so that refreshing or re-selecting a place does not pollute history.
    pub fn navigate(&mut self, location: Location) -> bool {
        if self.current.as_ref() == Some(&location) {
            return false;
        }
        if let Some(current) = self.current.replace(location) {
            self.back.push(current);
            if self.back.len() > MAX_HISTORY {
                self.back.remove(0);
            }
        }
        self.forward.clear();
        true
    }

    /// Replace the current location without touching either stack (refresh).
    pub fn replace_current(&mut self, location: Location) {
        self.current = Some(location);
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn back_target(&self) -> Option<&Location> {
        self.back.last()
    }

    pub fn forward_target(&self) -> Option<&Location> {
        self.forward.last()
    }

    pub fn go_back(&mut self) -> Option<Location> {
        let previous = self.back.pop()?;
        if let Some(current) = self.current.replace(previous.clone()) {
            self.forward.push(current);
        }
        Some(previous)
    }

    pub fn go_forward(&mut self) -> Option<Location> {
        let next = self.forward.pop()?;
        if let Some(current) = self.current.replace(next.clone()) {
            self.back.push(current);
        }
        Some(next)
    }

    /// Remove entries pointing to locations that no longer exist (used after
    /// a failed navigation attempt).
    pub fn retain_targets(&mut self, keep: impl Fn(&Location) -> bool) {
        self.back.retain(|loc| keep(loc));
        self.forward.retain(|loc| keep(loc));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(name: &str) -> Location {
        Location::from_path("/tmp").join(name)
    }

    #[test]
    fn back_forward_flow() {
        let mut history = History::new(None);
        assert!(!history.can_go_back());
        assert!(history.navigate(loc("a")));
        assert!(
            !history.navigate(loc("a")),
            "same location must not add history"
        );
        assert!(history.navigate(loc("b")));
        assert!(history.navigate(loc("c")));
        assert_eq!(history.current().unwrap(), &loc("c"));
        assert_eq!(history.go_back().unwrap(), loc("b"));
        assert_eq!(history.go_back().unwrap(), loc("a"));
        assert!(history.go_back().is_none());
        assert_eq!(history.go_forward().unwrap(), loc("b"));
        assert_eq!(history.go_forward().unwrap(), loc("c"));
        assert!(history.go_forward().is_none());
    }

    #[test]
    fn navigating_after_back_clears_forward_stack() {
        let mut history = History::new(Some(loc("a")));
        history.navigate(loc("b"));
        history.go_back();
        assert!(history.can_go_forward());
        history.navigate(loc("d"));
        assert!(!history.can_go_forward());
        assert_eq!(history.back_target().unwrap(), &loc("a"));
    }

    #[test]
    fn replace_current_does_not_touch_stacks() {
        let mut history = History::new(Some(loc("a")));
        history.navigate(loc("b"));
        history.replace_current(loc("b2"));
        assert_eq!(history.back_target().unwrap(), &loc("a"));
        assert!(!history.can_go_forward());
        assert_eq!(history.go_back().unwrap(), loc("a"));
        assert_eq!(history.go_forward().unwrap(), loc("b2"));
    }

    #[test]
    fn history_is_bounded() {
        let mut history = History::new(Some(loc("0")));
        for index in 1..=300 {
            history.navigate(loc(&index.to_string()));
        }
        let mut steps = 0;
        while history.go_back().is_some() {
            steps += 1;
        }
        assert_eq!(steps, MAX_HISTORY);
    }
}
