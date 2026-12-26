//! Internal extension points for HyprFiles.
//!
//! Plugins are compiled into the application: this crate defines stable
//! provider traits for context-menu actions, operations, previews, metadata
//! and archive formats, plus a registry that aggregates them. No dynamic
//! library loading, scripting runtime or network access is involved. External
//! integrations describe command lines explicitly (argv, never a shell) and
//! the UI must ask the user before running them.

mod terminal;

pub use terminal::{TerminalAction, resolve_terminal, resolve_terminal_with, spawn_terminal_at};

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use thiserror::Error;

/// Errors reported by plugins.
#[derive(Debug, Error)]
pub enum PluginError {
    #[error("unknown action: {0}")]
    UnknownAction(String),
    #[error("unknown operation: {0}")]
    UnknownOperation(String),
    #[error("unknown provider: {0}")]
    UnknownProvider(String),
    #[error("a provider with id '{0}' is already registered")]
    DuplicateProvider(String),
    #[error("action is not available in this context: {0}")]
    NotAvailable(String),
    #[error("feature is not available: {0}")]
    Unavailable(String),
    #[error("plugin operation failed: {0}")]
    Failed(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Selection passed to context-menu actions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionContext {
    /// Directory currently shown in the active pane.
    pub directory: PathBuf,
    /// Selected local paths (empty for background context menus).
    pub selection: Vec<PathBuf>,
}

impl ActionContext {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            selection: Vec::new(),
        }
    }

    pub fn with_selection(mut self, selection: Vec<PathBuf>) -> Self {
        self.selection = selection;
        self
    }

    pub fn single_selection(&self) -> Option<&Path> {
        if self.selection.len() == 1 {
            Some(&self.selection[0])
        } else {
            None
        }
    }
}

/// Description of one context-menu entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionInfo {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    /// Action should be hidden/disabled when nothing is selected.
    pub requires_selection: bool,
    /// Action supports more than one selected path.
    pub allows_multiple: bool,
}

/// Result of a plugin action.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionResult {
    /// Optional user-facing status message.
    pub message: Option<String>,
}

impl ActionResult {
    pub fn ok() -> Self {
        Self::default()
    }

    pub fn message(message: impl Into<String>) -> Self {
        Self {
            message: Some(message.into()),
        }
    }
}

/// A provider of context-menu actions.
pub trait ActionProvider: Send + Sync {
    /// Unique provider identifier (also used as the action id prefix).
    fn id(&self) -> &str;
    /// Actions contributed by this provider.
    fn actions(&self) -> Vec<ActionInfo>;
    /// Whether the action is currently usable. The default implementation
    /// interprets `requires_selection`.
    fn is_enabled(&self, action_id: &str, context: &ActionContext) -> bool {
        match self.actions().into_iter().find(|a| a.id == action_id) {
            Some(info) => !info.requires_selection || !context.selection.is_empty(),
            None => false,
        }
    }
    /// Execute an action. `action_id` is the unprefixed provider-local id.
    fn run(&self, action_id: &str, context: &ActionContext) -> Result<ActionResult, PluginError>;
}

/// Progress snapshot for long-running plugin operations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OperationProgress {
    pub done: u64,
    pub total: u64,
    pub current: Option<String>,
}

/// Input passed to a plugin operation.
pub struct OperationContext<'a> {
    pub sources: &'a [PathBuf],
    pub destination: Option<&'a Path>,
    pub cancel: &'a AtomicBool,
    pub progress: &'a mut dyn FnMut(OperationProgress),
}

/// Description of a plugin operation shown in menus/dialogs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationInfo {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub needs_destination: bool,
}

/// Outcome of a plugin operation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OperationReport {
    pub items_processed: u64,
    pub bytes_processed: u64,
    pub messages: Vec<String>,
    pub cancelled: bool,
}

/// A provider of batch operations operating on local paths.
pub trait OperationProvider: Send + Sync {
    fn id(&self) -> &str;
    fn operations(&self) -> Vec<OperationInfo>;
    fn run(
        &self,
        operation_id: &str,
        context: &mut OperationContext,
    ) -> Result<OperationReport, PluginError>;
}

/// A key/value metadata pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetadataField {
    pub label: String,
    pub value: String,
}

/// Request passed to preview/metadata providers.
pub struct PreviewRequest<'a> {
    pub path: &'a Path,
    /// Maximum bytes a textual preview should read.
    pub max_bytes: usize,
    pub cancel: &'a AtomicBool,
}

/// Content returned by a preview provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginPreview {
    Text {
        title: Option<String>,
        content: String,
    },
    Fields {
        title: Option<String>,
        fields: Vec<MetadataField>,
    },
}

/// A provider of extra previews for specific file types.
pub trait PreviewProvider: Send + Sync {
    fn id(&self) -> &str;
    /// Cheap check by extension/name; must not read file contents.
    fn supports(&self, path: &Path) -> bool;
    fn preview(&self, request: &PreviewRequest) -> Result<PluginPreview, PluginError>;
}

/// A provider of extra metadata fields.
pub trait MetadataProvider: Send + Sync {
    fn id(&self) -> &str;
    fn supports(&self, path: &Path) -> bool;
    fn metadata(&self, path: &Path, cancel: &AtomicBool)
    -> Result<Vec<MetadataField>, PluginError>;
}

/// One archive entry as seen by an archive provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginArchiveEntry {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    pub encrypted: bool,
}

/// A provider of additional archive formats.
pub trait ArchiveProvider: Send + Sync {
    fn id(&self) -> &str;
    /// Lower-case extensions without leading dot (e.g. `"rar"`).
    fn extensions(&self) -> Vec<String>;
    fn list(
        &self,
        path: &Path,
        password: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<Vec<PluginArchiveEntry>, PluginError>;
    fn extract(
        &self,
        path: &Path,
        destination: &Path,
        password: Option<&str>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<u64, PluginError>;
}

/// A resolved context-menu action from a specific provider.
#[derive(Clone)]
pub struct RegisteredAction {
    pub provider: Arc<dyn ActionProvider>,
    pub info: ActionInfo,
    /// Globally unique id: `provider_id:action_id`.
    pub full_id: String,
    pub enabled: bool,
}

/// An explicitly described external command (argv only, never a shell string).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub working_directory: Option<PathBuf>,
}

/// An integration that proposes launching an external program with the
/// current selection. The UI is responsible for user confirmation.
pub trait ExternalIntegration: Send + Sync {
    fn id(&self) -> &str;
    fn label(&self) -> &str;
    fn is_available(&self) -> bool;
    fn command(&self, context: &ActionContext) -> Result<ExternalCommand, PluginError>;
}

/// Registry aggregating all internal plugin providers.
#[derive(Default)]
pub struct PluginRegistry {
    actions: Vec<Arc<dyn ActionProvider>>,
    operations: Vec<Arc<dyn OperationProvider>>,
    previews: Vec<Arc<dyn PreviewProvider>>,
    metadata: Vec<Arc<dyn MetadataProvider>>,
    archives: Vec<Arc<dyn ArchiveProvider>>,
    integrations: Vec<Arc<dyn ExternalIntegration>>,
    ids: HashSet<String>,
}

impl PluginRegistry {
    /// Empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registry with HyprFiles' built-in providers (currently "Open in Terminal").
    pub fn with_builtins() -> Self {
        let mut registry = Self::new();
        // Registration of built-ins cannot fail on a fresh registry.
        let _ = registry.register_action(Arc::new(TerminalAction::new()));
        registry
    }

    fn register_id(&mut self, id: &str) -> Result<(), PluginError> {
        if id.is_empty() {
            return Err(PluginError::Failed(
                "provider id must not be empty".to_string(),
            ));
        }
        if !self.ids.insert(id.to_string()) {
            return Err(PluginError::DuplicateProvider(id.to_string()));
        }
        Ok(())
    }

    pub fn register_action(
        &mut self,
        provider: Arc<dyn ActionProvider>,
    ) -> Result<(), PluginError> {
        self.register_id(provider.id())?;
        self.actions.push(provider);
        Ok(())
    }

    pub fn register_operation(
        &mut self,
        provider: Arc<dyn OperationProvider>,
    ) -> Result<(), PluginError> {
        self.register_id(provider.id())?;
        self.operations.push(provider);
        Ok(())
    }

    pub fn register_preview(
        &mut self,
        provider: Arc<dyn PreviewProvider>,
    ) -> Result<(), PluginError> {
        self.register_id(provider.id())?;
        self.previews.push(provider);
        Ok(())
    }

    pub fn register_metadata(
        &mut self,
        provider: Arc<dyn MetadataProvider>,
    ) -> Result<(), PluginError> {
        self.register_id(provider.id())?;
        self.metadata.push(provider);
        Ok(())
    }

    pub fn register_archive(
        &mut self,
        provider: Arc<dyn ArchiveProvider>,
    ) -> Result<(), PluginError> {
        self.register_id(provider.id())?;
        self.archives.push(provider);
        Ok(())
    }

    pub fn register_integration(
        &mut self,
        integration: Arc<dyn ExternalIntegration>,
    ) -> Result<(), PluginError> {
        self.register_id(integration.id())?;
        self.integrations.push(integration);
        Ok(())
    }

    pub fn action_providers(&self) -> &[Arc<dyn ActionProvider>] {
        &self.actions
    }

    pub fn operation_providers(&self) -> &[Arc<dyn OperationProvider>] {
        &self.operations
    }

    pub fn preview_providers(&self) -> &[Arc<dyn PreviewProvider>] {
        &self.previews
    }

    pub fn metadata_providers(&self) -> &[Arc<dyn MetadataProvider>] {
        &self.metadata
    }

    pub fn archive_providers(&self) -> &[Arc<dyn ArchiveProvider>] {
        &self.archives
    }

    pub fn integrations(&self) -> &[Arc<dyn ExternalIntegration>] {
        &self.integrations
    }

    /// All actions applicable to `context`, in registration order. Disabled
    /// actions are returned with `enabled == false` so the UI can show them
    /// greyed out or omit them.
    pub fn context_actions(&self, context: &ActionContext) -> Vec<RegisteredAction> {
        let mut out = Vec::new();
        for provider in &self.actions {
            for info in provider.actions() {
                let enabled = provider.is_enabled(&info.id, context);
                let full_id = format!("{}:{}", provider.id(), info.id);
                out.push(RegisteredAction {
                    provider: Arc::clone(provider),
                    info,
                    full_id,
                    enabled,
                });
            }
        }
        out
    }

    /// Run an action by its full `provider:action` id.
    pub fn run_action(
        &self,
        full_id: &str,
        context: &ActionContext,
    ) -> Result<ActionResult, PluginError> {
        let (provider_id, action_id) = full_id
            .split_once(':')
            .ok_or_else(|| PluginError::UnknownAction(full_id.to_string()))?;
        let provider = self
            .actions
            .iter()
            .find(|p| p.id() == provider_id)
            .ok_or_else(|| PluginError::UnknownProvider(provider_id.to_string()))?;
        if !provider.actions().iter().any(|a| a.id == action_id) {
            return Err(PluginError::UnknownAction(full_id.to_string()));
        }
        if !provider.is_enabled(action_id, context) {
            return Err(PluginError::NotAvailable(full_id.to_string()));
        }
        provider.run(action_id, context)
    }

    /// Run a plugin operation by `provider:operation` id.
    pub fn run_operation(
        &self,
        full_id: &str,
        context: &mut OperationContext,
    ) -> Result<OperationReport, PluginError> {
        let (provider_id, operation_id) = full_id
            .split_once(':')
            .ok_or_else(|| PluginError::UnknownOperation(full_id.to_string()))?;
        let provider = self
            .operations
            .iter()
            .find(|p| p.id() == provider_id)
            .ok_or_else(|| PluginError::UnknownProvider(provider_id.to_string()))?;
        if !provider.operations().iter().any(|o| o.id == operation_id) {
            return Err(PluginError::UnknownOperation(full_id.to_string()));
        }
        provider.run(operation_id, context)
    }

    /// First preview provider supporting `path`, if any.
    pub fn preview_provider_for(&self, path: &Path) -> Option<Arc<dyn PreviewProvider>> {
        self.previews.iter().find(|p| p.supports(path)).cloned()
    }

    /// First archive provider claiming the file extension of `path`.
    pub fn archive_provider_for(&self, path: &Path) -> Option<Arc<dyn ArchiveProvider>> {
        let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
        self.archives
            .iter()
            .find(|p| p.extensions().iter().any(|e| e == &ext))
            .cloned()
    }

    /// Aggregate metadata from every supporting provider for `path`. Provider
    /// failures are reported as a `Plugin error` field so one broken plugin
    /// cannot hide the others.
    pub fn metadata_for(&self, path: &Path, cancel: &AtomicBool) -> Vec<MetadataField> {
        let mut fields = Vec::new();
        for provider in &self.metadata {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            if !provider.supports(path) {
                continue;
            }
            match provider.metadata(path, cancel) {
                Ok(mut extra) => fields.append(&mut extra),
                Err(err) => fields.push(MetadataField {
                    label: format!("{} error", provider.id()),
                    value: err.to_string(),
                }),
            }
        }
        fields
    }
}
