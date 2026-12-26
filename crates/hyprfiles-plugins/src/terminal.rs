//! Built-in "Open in Terminal" action.
//!
//! The terminal program comes from `$TERMINAL` or a list of well-known
//! emulators found on `PATH`. It is spawned directly with `current_dir` and no
//! shell, and never blocks the caller.

use crate::{ActionContext, ActionInfo, ActionProvider, ActionResult, PluginError};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CANDIDATES: [&str; 10] = [
    "kitty",
    "foot",
    "alacritty",
    "wezterm",
    "gnome-terminal",
    "konsole",
    "xfce4-terminal",
    "ptyxis",
    "xterm",
    "urxvt",
];

/// Locate a terminal emulator, preferring `$TERMINAL`, then well-known
/// candidates on `PATH`. `finder` resolves a program name to an executable.
pub fn resolve_terminal_with(
    env_terminal: Option<&str>,
    finder: &dyn Fn(&str) -> Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(raw) = env_terminal {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            // Allow a simple `program` or an absolute path; arguments in
            // $TERMINAL are intentionally ignored to keep argv unambiguous.
            let path = Path::new(trimmed);
            if path.is_absolute() {
                if is_executable(path) {
                    return Some(path.to_path_buf());
                }
            } else if let Some(found) = finder(trimmed) {
                return Some(found);
            }
        }
    }
    CANDIDATES.iter().find_map(|name| finder(name))
}

/// Resolve a terminal using the real environment and `PATH`.
pub fn resolve_terminal() -> Option<PathBuf> {
    let env_terminal = std::env::var("TERMINAL").ok();
    resolve_terminal_with(env_terminal.as_deref(), &find_in_path)
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn find_in_path(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let path = PathBuf::from(program);
        return is_executable(&path).then_some(path);
    }
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
}

/// Built-in action provider opening a terminal in the active directory.
pub struct TerminalAction;

impl TerminalAction {
    pub fn new() -> Self {
        Self
    }

    pub const PROVIDER_ID: &'static str = "builtin.terminal";
    pub const ACTION_ID: &'static str = "open";
}

impl Default for TerminalAction {
    fn default() -> Self {
        Self::new()
    }
}

impl ActionProvider for TerminalAction {
    fn id(&self) -> &str {
        Self::PROVIDER_ID
    }

    fn actions(&self) -> Vec<ActionInfo> {
        vec![ActionInfo {
            id: Self::ACTION_ID.to_string(),
            label: "Open in Terminal".to_string(),
            description: Some("Open a terminal window in the current folder".to_string()),
            requires_selection: false,
            allows_multiple: false,
        }]
    }

    fn is_enabled(&self, action_id: &str, context: &ActionContext) -> bool {
        action_id == Self::ACTION_ID && context.selection.is_empty() && context.directory.is_dir()
    }

    fn run(&self, action_id: &str, context: &ActionContext) -> Result<ActionResult, PluginError> {
        if action_id != Self::ACTION_ID {
            return Err(PluginError::UnknownAction(action_id.to_string()));
        }
        if !context.selection.is_empty() || !context.directory.is_dir() {
            return Err(PluginError::NotAvailable(action_id.to_string()));
        }
        let name = spawn_terminal_at(&context.directory, "")?;
        Ok(ActionResult::message(format!(
            "Opened {name} in {}",
            context.directory.display()
        )))
    }
}

/// Start a terminal emulator in `directory`, preferring `preferred` (from
/// settings), then `$TERMINAL`, then well-known emulators on `PATH`.
/// The program is spawned with fixed argv (never through a shell) and a
/// null stdin/stdout/stderr so it cannot block the UI. Returns the program
/// name that was started.
pub fn spawn_terminal_at(directory: &Path, preferred: &str) -> Result<String, PluginError> {
    if !directory.is_dir() {
        return Err(PluginError::NotAvailable(directory.display().to_string()));
    }
    let env_terminal = std::env::var("TERMINAL").ok();
    let preferred = preferred.trim();
    let terminal = if !preferred.is_empty() {
        resolve_terminal_with(Some(preferred), &find_in_path)
    } else {
        None
    }
    .or_else(|| resolve_terminal_with(env_terminal.as_deref(), &find_in_path));
    let Some(terminal) = terminal else {
        return Err(PluginError::Unavailable(
            "no terminal emulator found (set $TERMINAL, choose one in Settings, or install kitty, foot, alacritty, ...)".to_string(),
        ));
    };
    Command::new(&terminal)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| {
            PluginError::Failed(format!("cannot start {}: {err}", terminal.display()))
        })?;
    let name = terminal
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(name)
}
