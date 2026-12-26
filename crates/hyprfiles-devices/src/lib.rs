//! Volume, mount and filesystem-usage integration built on GIO's
//! `VolumeMonitor`.
//!
//! HyprFiles never elevates privileges itself: mounting, unmounting and
//! ejecting go through GIO, so any authorization is handled by the desktop's
//! polkit agent. Operations are asynchronous; blocking wrappers are provided
//! for worker threads and tests, and non-blocking variants let the GTK thread
//! drive GIO callbacks on its own main context.

use gio::prelude::*;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use thiserror::Error;

/// Kind of entry returned by [`list_devices`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    /// A volume known to the monitor (may be mounted or unmounted).
    Volume,
    /// A mount without an associated volume (network shares, bind mounts...).
    Mount,
}

/// One sidebar/device-panel entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeItem {
    /// Opaque, stable identifier used by the action functions.
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub icon: Option<String>,
    pub symbolic_icon: Option<String>,
    /// Kernel device node (`/dev/sdb1`) when known.
    pub device_path: Option<String>,
    /// URI of the mount root when mounted.
    pub mount_uri: Option<String>,
    /// URI to open the volume even when not mounted (e.g. activation root).
    pub target_uri: Option<String>,
    pub is_mounted: bool,
    pub is_removable: bool,
    pub can_mount: bool,
    pub can_unmount: bool,
    pub can_eject: bool,
    pub drive_name: Option<String>,
    pub uuid: Option<String>,
    pub label: Option<String>,
}

impl VolumeItem {
    pub fn is_mounted(&self) -> bool {
        self.is_mounted
    }

    /// URI that should be navigated to when the item is activated.
    pub fn open_uri(&self) -> Option<&str> {
        self.mount_uri.as_deref().or(self.target_uri.as_deref())
    }
}

/// Filesystem capacity information for a mount point.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilesystemUsage {
    pub size: u64,
    pub used: u64,
    pub free: u64,
    pub filesystem_type: Option<String>,
    pub name: Option<String>,
    pub read_only: bool,
}

/// Errors returned by device operations.
#[derive(Debug, Error)]
pub enum DeviceError {
    #[error("GIO error: {0}")]
    Gio(#[from] glib::Error),
    #[error("device not found: {0}")]
    NotFound(String),
    #[error("operation not supported: {0}")]
    Unsupported(String),
    #[error("operation timed out")]
    Timeout,
    #[error("operation was cancelled")]
    Cancelled,
    #[error("operation result channel closed unexpectedly")]
    ChannelClosed,
}

/// The process-wide GIO volume monitor, for connecting change signals in the UI.
pub fn monitor() -> gio::VolumeMonitor {
    gio::VolumeMonitor::get()
}

fn icon_name(icon: &gio::Icon) -> Option<String> {
    if let Some(themed) = icon.downcast_ref::<gio::ThemedIcon>() {
        return themed.names().into_iter().next().map(|n| n.to_string());
    }
    None
}

fn volume_item(volume: &gio::Volume) -> VolumeItem {
    let mount = volume.get_mount();
    let drive = volume.drive();
    let uuid = volume.uuid().map(|value| value.to_string());
    let device_path = volume
        .identifier(gio::VOLUME_IDENTIFIER_KIND_UNIX_DEVICE)
        .map(|value| value.to_string());
    let label = volume
        .identifier(gio::VOLUME_IDENTIFIER_KIND_LABEL)
        .map(|value| value.to_string());
    let name = volume.name().to_string();
    let id = match (&uuid, &device_path) {
        (Some(uuid), _) => format!("volume:uuid:{uuid}"),
        (None, Some(device)) => format!("volume:dev:{device}"),
        (None, None) => format!("volume:name:{name}"),
    };
    let mount_uri = mount.as_ref().map(|m| m.root().uri().to_string());
    let target_uri = mount_uri
        .clone()
        .or_else(|| volume.activation_root().map(|file| file.uri().to_string()));
    let drive_name = drive.as_ref().map(|d| d.name().to_string());
    let is_removable = drive
        .as_ref()
        .is_some_and(|d| d.is_removable() || d.is_media_removable());
    let can_eject = volume.can_eject();
    let can_unmount = mount
        .as_ref()
        .is_some_and(|m| m.can_unmount() || m.can_eject());
    VolumeItem {
        id,
        name,
        kind: DeviceKind::Volume,
        icon: icon_name(&volume.icon()).filter(|s| !s.is_empty()),
        symbolic_icon: icon_name(&volume.symbolic_icon()).filter(|s| !s.is_empty()),
        device_path,
        mount_uri,
        target_uri,
        is_mounted: mount.is_some(),
        is_removable,
        can_mount: !mount.is_some() && volume.can_mount(),
        can_unmount,
        can_eject,
        drive_name,
        uuid,
        label,
    }
}

fn mount_item(mount: &gio::Mount) -> VolumeItem {
    let root = mount.root();
    let uri = root.uri().to_string();
    let name = mount.name().to_string();
    let drive = mount.drive();
    let volume = mount.volume();
    let uuid = mount.uuid().map(|v| v.to_string()).or_else(|| {
        volume
            .as_ref()
            .and_then(|v| v.uuid().map(|u| u.to_string()))
    });
    let label = volume.as_ref().and_then(|v| {
        v.identifier(gio::VOLUME_IDENTIFIER_KIND_LABEL)
            .map(|l| l.to_string())
    });
    let is_removable = drive
        .as_ref()
        .is_some_and(|d| d.is_removable() || d.is_media_removable());
    VolumeItem {
        id: format!("mount:{uri}"),
        name,
        kind: DeviceKind::Mount,
        icon: icon_name(&mount.icon()).filter(|s| !s.is_empty()),
        symbolic_icon: icon_name(&mount.symbolic_icon()).filter(|s| !s.is_empty()),
        device_path: None,
        mount_uri: Some(uri.clone()),
        target_uri: Some(uri),
        is_mounted: true,
        is_removable,
        can_mount: false,
        can_unmount: mount.can_unmount() || mount.can_eject(),
        can_eject: mount.can_eject(),
        drive_name: drive.map(|d| d.name().to_string()),
        uuid,
        label,
    }
}

/// Enumerate volumes and mounts known to GIO. Does not perform any blocking
/// filesystem or network I/O.
pub fn list_devices() -> Vec<VolumeItem> {
    let monitor = monitor();
    let mut items = Vec::new();
    let mut covered_mounts = std::collections::HashSet::new();
    for volume in monitor.volumes() {
        let item = volume_item(&volume);
        if let Some(uri) = &item.mount_uri {
            covered_mounts.insert(uri.clone());
        }
        items.push(item);
    }
    for mount in monitor.mounts() {
        let uri = mount.root().uri().to_string();
        if covered_mounts.contains(&uri) || mount.is_shadowed() {
            continue;
        }
        covered_mounts.insert(uri);
        items.push(mount_item(&mount));
    }
    items
}

fn find_volume(id: &str) -> Option<gio::Volume> {
    monitor()
        .volumes()
        .into_iter()
        .find(|volume| volume_item(volume).id == id)
}

fn find_mount(id: &str) -> Option<gio::Mount> {
    let monitor = monitor();
    monitor
        .mounts()
        .into_iter()
        .find(|mount| format!("mount:{}", mount.root().uri()) == id || mount_item(mount).id == id)
        .or_else(|| {
            monitor.volumes().into_iter().find_map(|volume| {
                let item = volume_item(&volume);
                if item.id == id {
                    volume.get_mount()
                } else {
                    None
                }
            })
        })
}

struct ContextGuard {
    context: glib::MainContext,
}

impl ContextGuard {
    fn new() -> Self {
        Self {
            context: glib::MainContext::new(),
        }
    }

    fn run<T>(&self, f: impl FnOnce() -> Result<T, DeviceError>) -> Result<T, DeviceError> {
        self.context
            .with_thread_default(f)
            .map_err(|_| DeviceError::ChannelClosed)?
    }

    fn wait<T>(
        &self,
        rx: &Receiver<Result<T, DeviceError>>,
        timeout: Duration,
    ) -> Result<T, DeviceError> {
        let deadline = Instant::now() + timeout;
        loop {
            while self.context.iteration(false) {}
            match rx.try_recv() {
                Ok(result) => return result,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    return Err(DeviceError::ChannelClosed);
                }
            }
            if Instant::now() >= deadline {
                return Err(DeviceError::Timeout);
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }
}

fn map_cancel(err: glib::Error) -> DeviceError {
    if err.matches(gio::IOErrorEnum::Cancelled) {
        DeviceError::Cancelled
    } else {
        DeviceError::Gio(err)
    }
}

/// Mount a volume by item id, blocking up to `timeout` while dispatching GIO
/// callbacks on a private main context. Intended for worker threads/tests.
pub fn mount_item_blocking(id: &str, timeout: Duration) -> Result<Option<String>, DeviceError> {
    let ctx = ContextGuard::new();
    ctx.run(|| {
        let volume = find_volume(id).ok_or_else(|| DeviceError::NotFound(id.to_string()))?;
        if volume.get_mount().is_some() {
            return Ok(volume_item(&volume).mount_uri);
        }
        if !volume.can_mount() {
            return Err(DeviceError::Unsupported(
                "volume cannot be mounted".to_string(),
            ));
        }
        let (tx, rx): (Sender<Result<(), DeviceError>>, _) = channel();
        volume.mount(
            gio::MountMountFlags::NONE,
            None::<&gio::MountOperation>,
            None::<&gio::Cancellable>,
            move |result| {
                let _ = tx.send(result.map_err(map_cancel));
            },
        );
        ctx.wait(&rx, timeout)?;
        let mount_uri = volume
            .get_mount()
            .map(|mount| mount.root().uri().to_string())
            .or_else(|| volume.activation_root().map(|file| file.uri().to_string()));
        Ok(mount_uri)
    })
}

/// Unmount a volume or mount by item id. Blocking wrapper for worker threads.
pub fn unmount_item_blocking(id: &str, force: bool, timeout: Duration) -> Result<(), DeviceError> {
    let ctx = ContextGuard::new();
    ctx.run(|| {
        let mount = find_mount(id).ok_or_else(|| DeviceError::NotFound(id.to_string()))?;
        let flags = if force {
            gio::MountUnmountFlags::FORCE
        } else {
            gio::MountUnmountFlags::NONE
        };
        let (tx, rx): (Sender<Result<(), DeviceError>>, _) = channel();
        mount.unmount_with_operation(
            flags,
            None::<&gio::MountOperation>,
            None::<&gio::Cancellable>,
            move |result| {
                let _ = tx.send(result.map_err(map_cancel));
            },
        );
        ctx.wait(&rx, timeout)
    })
}

/// Eject a volume, drive or mount by item id. Blocking wrapper for worker threads.
pub fn eject_item_blocking(id: &str, timeout: Duration) -> Result<(), DeviceError> {
    let ctx = ContextGuard::new();
    ctx.run(|| {
        let (tx, rx): (Sender<Result<(), DeviceError>>, _) = channel();
        if let Some(volume) = find_volume(id) {
            if volume.can_eject() {
                let sender = tx.clone();
                volume.eject_with_operation(
                    gio::MountUnmountFlags::NONE,
                    None::<&gio::MountOperation>,
                    None::<&gio::Cancellable>,
                    move |result| {
                        let _ = sender.send(result.map_err(map_cancel));
                    },
                );
            } else if let Some(drive) = volume.drive().filter(|drive| drive.can_eject()) {
                drive.eject_with_operation(
                    gio::MountUnmountFlags::NONE,
                    None::<&gio::MountOperation>,
                    None::<&gio::Cancellable>,
                    move |result| {
                        let _ = tx.send(result.map_err(map_cancel));
                    },
                );
            } else {
                return Err(DeviceError::Unsupported(
                    "device cannot be ejected".to_string(),
                ));
            }
        } else if let Some(mount) = find_mount(id).filter(|mount| mount.can_eject()) {
            mount.eject_with_operation(
                gio::MountUnmountFlags::NONE,
                None::<&gio::MountOperation>,
                None::<&gio::Cancellable>,
                move |result| {
                    let _ = tx.send(result.map_err(map_cancel));
                },
            );
        } else {
            return Err(DeviceError::NotFound(id.to_string()));
        }
        ctx.wait(&rx, timeout)
    })
}

// ---- Non-blocking variants for use on the GTK main thread -----------------

/// Mount a volume without blocking; `callback` runs on the caller's main context.
pub fn mount_item_async<F: FnOnce(Result<Option<String>, DeviceError>) + 'static>(
    id: &str,
    mount_operation: Option<&gio::MountOperation>,
    cancellable: Option<&gio::Cancellable>,
    callback: F,
) {
    let Some(volume) = find_volume(id) else {
        callback(Err(DeviceError::NotFound(id.to_string())));
        return;
    };
    if volume.get_mount().is_some() {
        callback(Ok(volume_item(&volume).mount_uri));
        return;
    }
    if !volume.can_mount() {
        callback(Err(DeviceError::Unsupported(
            "volume cannot be mounted".to_string(),
        )));
        return;
    }
    let volume_clone = volume.clone();
    volume.mount(
        gio::MountMountFlags::NONE,
        mount_operation,
        cancellable,
        move |result| match result {
            Ok(()) => {
                let uri = volume_clone
                    .get_mount()
                    .map(|m| m.root().uri().to_string())
                    .or_else(|| volume_clone.activation_root().map(|f| f.uri().to_string()));
                callback(Ok(uri));
            }
            Err(err) => callback(Err(map_cancel(err))),
        },
    );
}

/// Unmount without blocking; `callback` runs on the caller's main context.
pub fn unmount_item_async<F: FnOnce(Result<(), DeviceError>) + 'static>(
    id: &str,
    force: bool,
    mount_operation: Option<&gio::MountOperation>,
    cancellable: Option<&gio::Cancellable>,
    callback: F,
) {
    let Some(mount) = find_mount(id) else {
        callback(Err(DeviceError::NotFound(id.to_string())));
        return;
    };
    let flags = if force {
        gio::MountUnmountFlags::FORCE
    } else {
        gio::MountUnmountFlags::NONE
    };
    mount.unmount_with_operation(flags, mount_operation, cancellable, move |result| {
        callback(result.map_err(map_cancel));
    });
}

/// Eject without blocking; `callback` runs on the caller's main context.
pub fn eject_item_async<F: FnOnce(Result<(), DeviceError>) + 'static>(
    id: &str,
    mount_operation: Option<&gio::MountOperation>,
    cancellable: Option<&gio::Cancellable>,
    callback: F,
) {
    if let Some(volume) = find_volume(id) {
        if volume.can_eject() {
            volume.eject_with_operation(
                gio::MountUnmountFlags::NONE,
                mount_operation,
                cancellable,
                move |result| callback(result.map_err(map_cancel)),
            );
        } else if let Some(drive) = volume.drive().filter(|d| d.can_eject()) {
            drive.eject_with_operation(
                gio::MountUnmountFlags::NONE,
                mount_operation,
                cancellable,
                move |result| callback(result.map_err(map_cancel)),
            );
        } else {
            callback(Err(DeviceError::Unsupported(
                "device cannot be ejected".to_string(),
            )));
        }
    } else if let Some(mount) = find_mount(id).filter(|m| m.can_eject()) {
        mount.eject_with_operation(
            gio::MountUnmountFlags::NONE,
            mount_operation,
            cancellable,
            move |result| callback(result.map_err(map_cancel)),
        );
    } else {
        callback(Err(DeviceError::NotFound(id.to_string())));
    }
}

const USAGE_ATTRIBUTES: &str = "filesystem::size,filesystem::free,filesystem::used,filesystem::type,filesystem::name,filesystem::readonly";

/// Query capacity information for a local path or a URI such as `file:///`.
pub fn filesystem_usage(target: &str) -> Result<FilesystemUsage, DeviceError> {
    let file = if target.contains("://") {
        gio::File::for_uri(target)
    } else {
        gio::File::for_path(target)
    };
    let info = file
        .query_filesystem_info(USAGE_ATTRIBUTES, gio::Cancellable::NONE)
        .map_err(|err| {
            if err.matches(gio::IOErrorEnum::Cancelled) {
                DeviceError::Cancelled
            } else {
                DeviceError::Gio(err)
            }
        })?;
    Ok(usage_from_info(&info))
}

fn usage_from_info(info: &gio::FileInfo) -> FilesystemUsage {
    let attr_u64 = |name: &str| {
        info.has_attribute(name)
            .then(|| info.attribute_uint64(name))
    };
    let size = attr_u64("filesystem::size").unwrap_or(0);
    let free = attr_u64("filesystem::free").unwrap_or(0);
    let used = attr_u64("filesystem::used").unwrap_or_else(|| size.saturating_sub(free));
    let filesystem_type = info
        .has_attribute("filesystem::type")
        .then(|| info.attribute_string("filesystem::type"))
        .flatten()
        .map(|v| v.to_string())
        .filter(|v| !v.is_empty());
    let name = info
        .has_attribute("filesystem::name")
        .then(|| info.attribute_string("filesystem::name"))
        .flatten()
        .map(|v| v.to_string())
        .filter(|v| !v.is_empty());
    let read_only =
        info.has_attribute("filesystem::readonly") && info.boolean("filesystem::readonly");
    FilesystemUsage {
        size,
        used,
        free,
        filesystem_type,
        name,
        read_only,
    }
}

/// Resolve a mount point to its "used/total" summary using GIO.
pub fn usage_summary(target: &str) -> Option<(u64, u64)> {
    let usage = filesystem_usage(target).ok()?;
    (usage.size > 0).then_some((usage.used, usage.size))
}
