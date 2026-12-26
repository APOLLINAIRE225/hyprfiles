use hyprfiles_plugins::{
    ActionContext, ActionInfo, ActionProvider, ActionResult, ArchiveProvider, ExternalCommand,
    ExternalIntegration, MetadataField, MetadataProvider, OperationContext, OperationInfo,
    OperationProvider, OperationReport, PluginArchiveEntry, PluginError, PluginPreview,
    PluginRegistry, PreviewProvider, PreviewRequest, TerminalAction, resolve_terminal_with,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

struct MockActions;

impl ActionProvider for MockActions {
    fn id(&self) -> &str {
        "mock.actions"
    }
    fn actions(&self) -> Vec<ActionInfo> {
        vec![
            ActionInfo {
                id: "count".into(),
                label: "Count selection".into(),
                description: None,
                requires_selection: true,
                allows_multiple: true,
            },
            ActionInfo {
                id: "fail".into(),
                label: "Fail".into(),
                description: None,
                requires_selection: false,
                allows_multiple: false,
            },
        ]
    }
    fn run(&self, action_id: &str, context: &ActionContext) -> Result<ActionResult, PluginError> {
        match action_id {
            "count" => Ok(ActionResult::message(format!(
                "{} items in {}",
                context.selection.len(),
                context.directory.display()
            ))),
            "fail" => Err(PluginError::Failed("mock failure".into())),
            other => Err(PluginError::UnknownAction(other.into())),
        }
    }
}

struct MockOperation;

impl OperationProvider for MockOperation {
    fn id(&self) -> &str {
        "mock.ops"
    }
    fn operations(&self) -> Vec<OperationInfo> {
        vec![OperationInfo {
            id: "total-size".into(),
            label: "Total size".into(),
            description: Some("Sum sizes".into()),
            needs_destination: false,
        }]
    }
    fn run(
        &self,
        operation_id: &str,
        context: &mut OperationContext,
    ) -> Result<OperationReport, PluginError> {
        if operation_id != "total-size" {
            return Err(PluginError::UnknownOperation(operation_id.into()));
        }
        let mut report = OperationReport::default();
        let total = context.sources.len() as u64;
        for (index, source) in context.sources.iter().enumerate() {
            if context.cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            let size = std::fs::metadata(source).map(|m| m.len()).unwrap_or(0);
            report.items_processed += 1;
            report.bytes_processed += size;
            (context.progress)(hyprfiles_plugins::OperationProgress {
                done: index as u64 + 1,
                total,
                current: Some(source.display().to_string()),
            });
        }
        Ok(report)
    }
}

struct MockPreview;

impl PreviewProvider for MockPreview {
    fn id(&self) -> &str {
        "mock.preview"
    }
    fn supports(&self, path: &Path) -> bool {
        path.extension().and_then(|e| e.to_str()) == Some("mock")
    }
    fn preview(&self, request: &PreviewRequest) -> Result<PluginPreview, PluginError> {
        let raw = std::fs::read_to_string(request.path)?;
        Ok(PluginPreview::Text {
            title: Some("Mock preview".into()),
            content: raw.chars().take(request.max_bytes).collect(),
        })
    }
}

struct MockMetadata;

impl MetadataProvider for MockMetadata {
    fn id(&self) -> &str {
        "mock.meta"
    }
    fn supports(&self, path: &Path) -> bool {
        path.extension().and_then(|e| e.to_str()) == Some("mock")
    }
    fn metadata(
        &self,
        path: &Path,
        _cancel: &AtomicBool,
    ) -> Result<Vec<MetadataField>, PluginError> {
        Ok(vec![MetadataField {
            label: "Mock path".into(),
            value: path.display().to_string(),
        }])
    }
}

struct MockArchive;

impl ArchiveProvider for MockArchive {
    fn id(&self) -> &str {
        "mock.archive"
    }
    fn extensions(&self) -> Vec<String> {
        vec!["mockarc".into()]
    }
    fn list(
        &self,
        path: &Path,
        _password: Option<&str>,
        _cancel: &AtomicBool,
    ) -> Result<Vec<PluginArchiveEntry>, PluginError> {
        Ok(vec![PluginArchiveEntry {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            size: 123,
            is_dir: false,
            encrypted: false,
        }])
    }
    fn extract(
        &self,
        _path: &Path,
        _destination: &Path,
        _password: Option<&str>,
        _cancel: &AtomicBool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<u64, PluginError> {
        progress(123, 123);
        Ok(123)
    }
}

struct MockIntegration;

impl ExternalIntegration for MockIntegration {
    fn id(&self) -> &str {
        "mock.external"
    }
    fn label(&self) -> &str {
        "Mock tool"
    }
    fn is_available(&self) -> bool {
        true
    }
    fn command(&self, context: &ActionContext) -> Result<ExternalCommand, PluginError> {
        Ok(ExternalCommand {
            program: PathBuf::from("/usr/bin/mock-tool"),
            args: context
                .selection
                .iter()
                .map(|p| p.display().to_string())
                .collect(),
            working_directory: Some(context.directory.clone()),
        })
    }
}

#[test]
fn registry_aggregates_providers_and_rejects_duplicates() {
    let mut registry = PluginRegistry::with_builtins();
    registry.register_action(Arc::new(MockActions)).unwrap();
    registry
        .register_operation(Arc::new(MockOperation))
        .unwrap();
    registry.register_preview(Arc::new(MockPreview)).unwrap();
    registry.register_metadata(Arc::new(MockMetadata)).unwrap();
    registry.register_archive(Arc::new(MockArchive)).unwrap();
    registry
        .register_integration(Arc::new(MockIntegration))
        .unwrap();

    assert!(matches!(
        registry.register_action(Arc::new(MockActions)),
        Err(PluginError::DuplicateProvider(id)) if id == "mock.actions"
    ));
    // Ids are unique across provider kinds as well.
    assert!(matches!(
        registry.register_preview(Arc::new(MockPreview)),
        Err(PluginError::DuplicateProvider(id)) if id == "mock.preview"
    ));

    let dir = tempfile::tempdir().unwrap();
    let ctx = ActionContext::new(dir.path());
    let actions = registry.context_actions(&ctx);
    let ids: Vec<&str> = actions.iter().map(|a| a.full_id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "builtin.terminal:open",
            "mock.actions:count",
            "mock.actions:fail"
        ]
    );
    let count = actions
        .iter()
        .find(|a| a.full_id == "mock.actions:count")
        .unwrap();
    assert!(
        !count.enabled,
        "requires_selection action is disabled without a selection"
    );
    assert!(
        actions
            .iter()
            .find(|a| a.full_id == "mock.actions:fail")
            .unwrap()
            .enabled
    );

    let selected = ActionContext::new(dir.path()).with_selection(vec![dir.path().join("a")]);
    let actions = registry.context_actions(&selected);
    assert!(
        actions
            .iter()
            .find(|a| a.full_id == "mock.actions:count")
            .unwrap()
            .enabled
    );
    // Built-in terminal action only applies to empty selection.
    assert!(
        !actions
            .iter()
            .find(|a| a.full_id == "builtin.terminal:open")
            .unwrap()
            .enabled
    );
}

#[test]
fn actions_run_and_errors_propagate() {
    let mut registry = PluginRegistry::with_builtins();
    registry.register_action(Arc::new(MockActions)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ctx = ActionContext::new(dir.path())
        .with_selection(vec![dir.path().join("one"), dir.path().join("two")]);
    let result = registry.run_action("mock.actions:count", &ctx).unwrap();
    assert_eq!(
        result.message.as_deref(),
        Some(format!("2 items in {}", dir.path().display()).as_str())
    );
    assert!(matches!(
        registry.run_action("mock.actions:fail", &ctx),
        Err(PluginError::Failed(_))
    ));
    assert!(matches!(
        registry.run_action("mock.actions:missing", &ctx),
        Err(PluginError::UnknownAction(_))
    ));
    assert!(matches!(
        registry.run_action("nobody:count", &ctx),
        Err(PluginError::UnknownProvider(_))
    ));
    assert!(matches!(
        registry.run_action("no-colon", &ctx),
        Err(PluginError::UnknownAction(_))
    ));

    // Selection-requiring action refuses to run without selection.
    let empty = ActionContext::new(dir.path());
    assert!(matches!(
        registry.run_action("mock.actions:count", &empty),
        Err(PluginError::NotAvailable(_))
    ));
    // Built-in terminal action reports unavailable when not in a directory (file path).
    let file = dir.path().join("file.txt");
    std::fs::write(&file, b"x").unwrap();
    let bad = ActionContext::new(&file);
    assert!(matches!(
        registry.run_action("builtin.terminal:open", &bad),
        Err(PluginError::NotAvailable(_))
    ));
}

#[test]
fn operations_preview_metadata_archive_and_integration() {
    let mut registry = PluginRegistry::new();
    registry
        .register_operation(Arc::new(MockOperation))
        .unwrap();
    registry.register_preview(Arc::new(MockPreview)).unwrap();
    registry.register_metadata(Arc::new(MockMetadata)).unwrap();
    registry.register_archive(Arc::new(MockArchive)).unwrap();
    registry
        .register_integration(Arc::new(MockIntegration))
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("one.mock");
    let two = dir.path().join("two.mock");
    std::fs::write(&one, b"hello mock").unwrap();
    std::fs::write(&two, b"12345").unwrap();
    let other = dir.path().join("plain.txt");
    std::fs::write(&other, b"plain").unwrap();

    // Operation with cancellation flag and progress.
    let cancel = AtomicBool::new(false);
    let progress_calls = std::cell::Cell::new(0usize);
    let sources = vec![one.clone(), two.clone()];
    let mut ctx = OperationContext {
        sources: &sources,
        destination: None,
        cancel: &cancel,
        progress: &mut |p| {
            progress_calls.set(progress_calls.get() + 1);
            assert_eq!(p.total, 2);
        },
    };
    let report = registry
        .run_operation("mock.ops:total-size", &mut ctx)
        .unwrap();
    assert_eq!(report.items_processed, 2);
    assert_eq!(report.bytes_processed, 5 + 10);
    assert_eq!(progress_calls.get(), 2);
    assert!(matches!(
        registry.run_operation("mock.ops:nope", &mut ctx),
        Err(PluginError::UnknownOperation(_))
    ));
    cancel.store(true, Ordering::SeqCst);
    let mut cancelled_ctx = OperationContext {
        sources: &sources,
        destination: None,
        cancel: &cancel,
        progress: &mut |_| panic!("must not report progress after cancellation"),
    };
    let report = registry
        .run_operation("mock.ops:total-size", &mut cancelled_ctx)
        .unwrap();
    assert!(report.cancelled);
    assert_eq!(report.items_processed, 0);

    // Preview provider selection by "cheap" support check.
    let provider = registry
        .preview_provider_for(&one)
        .expect("mock preview supports .mock");
    assert!(registry.preview_provider_for(&other).is_none());
    let cancel = AtomicBool::new(false);
    let preview = provider
        .preview(&PreviewRequest {
            path: &one,
            max_bytes: 4,
            cancel: &cancel,
        })
        .unwrap();
    match preview {
        PluginPreview::Text { title, content } => {
            assert_eq!(title.as_deref(), Some("Mock preview"));
            assert_eq!(content, "hell");
        }
        other => panic!("unexpected preview: {other:?}"),
    }
    // Missing file surfaces an I/O error.
    assert!(matches!(
        provider.preview(&PreviewRequest {
            path: &dir.path().join("gone.mock"),
            max_bytes: 10,
            cancel: &cancel
        }),
        Err(PluginError::Io(_))
    ));

    // Metadata aggregation skips unsupported files.
    let fields = registry.metadata_for(&one, &cancel);
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].label, "Mock path");
    assert!(registry.metadata_for(&other, &cancel).is_empty());

    // Archive provider lookup by extension.
    let archive_provider = registry
        .archive_provider_for(Path::new("/tmp/x.MOCKARC"))
        .expect("case-insensitive ext");
    let entries = archive_provider
        .list(Path::new("/tmp/x.MOCKARC"), None, &cancel)
        .unwrap();
    assert_eq!(entries[0].size, 123);
    assert!(
        registry
            .archive_provider_for(Path::new("/tmp/x.zip"))
            .is_none()
    );
    let mut extract_ticks = 0;
    let written = archive_provider
        .extract(
            Path::new("/tmp/x.MOCKARC"),
            dir.path(),
            None,
            &cancel,
            &mut |done, total| {
                assert_eq!(done, total);
                extract_ticks += 1;
            },
        )
        .unwrap();
    assert_eq!(written, 123);
    assert_eq!(extract_ticks, 1);

    // External integrations describe argv only.
    let integration = &registry.integrations()[0];
    assert!(integration.is_available());
    let ctx = ActionContext::new(dir.path()).with_selection(vec![one.clone()]);
    let command = integration.command(&ctx).unwrap();
    assert_eq!(command.program, PathBuf::from("/usr/bin/mock-tool"));
    assert_eq!(command.args, vec![one.display().to_string()]);
    assert_eq!(command.working_directory.as_deref(), Some(dir.path()));
}

#[test]
fn terminal_resolution_prefers_env_then_candidates() {
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("myterm");
    std::fs::write(&fake, b"#!/bin/sh\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let non_exec = dir.path().join("notexec");
    std::fs::write(&non_exec, b"").unwrap();

    // $TERMINAL wins when resolvable.
    let finder = |name: &str| {
        if name == "myterm" {
            Some(fake.clone())
        } else if name == "kitty" {
            Some(PathBuf::from("/usr/bin/kitty"))
        } else {
            None
        }
    };
    assert_eq!(
        resolve_terminal_with(Some("myterm"), &finder),
        Some(fake.clone())
    );
    assert_eq!(
        resolve_terminal_with(Some("/abs/path"), &finder),
        Some(PathBuf::from("/usr/bin/kitty")),
        "missing absolute path falls back"
    );
    assert_eq!(
        resolve_terminal_with(Some("myterm"), &finder),
        Some(fake.clone())
    );
    // Fall back to well-known candidates when $TERMINAL is missing or invalid.
    assert_eq!(
        resolve_terminal_with(None, &finder),
        Some(PathBuf::from("/usr/bin/kitty"))
    );
    assert_eq!(
        resolve_terminal_with(Some("does-not-exist"), &finder),
        Some(PathBuf::from("/usr/bin/kitty"))
    );
    assert_eq!(
        resolve_terminal_with(Some(""), &finder),
        Some(PathBuf::from("/usr/bin/kitty"))
    );
    assert_eq!(resolve_terminal_with(None, &|_| None), None);
    assert_eq!(
        resolve_terminal_with(Some(&non_exec.display().to_string()), &|_| None),
        None
    );
    // No shell metacharacter interpretation: a value with arguments is not split.
    // It is never split: lookup uses the literal value, fails and falls back.
    assert_eq!(
        resolve_terminal_with(Some("kitty --single-instance"), &finder),
        Some(PathBuf::from("/usr/bin/kitty"))
    );
    assert_eq!(
        resolve_terminal_with(Some("kitty --single-instance"), &|_| None),
        None
    );

    // Built-in provider metadata.
    let action = TerminalAction::new();
    let infos = action.actions();
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].label, "Open in Terminal");
    assert_eq!(action.id(), "builtin.terminal");
    assert!(matches!(
        PluginRegistry::with_builtins()
            .run_action("builtin.terminal:open", &ActionContext::new(dir.path())),
        Ok(_) | Err(PluginError::Unavailable(_))
    ));
    assert!(ActionProvider::id(&TerminalAction) == "builtin.terminal");
}
