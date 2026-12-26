use hyprfiles_devices::{
    DeviceError, DeviceKind, eject_item_blocking, filesystem_usage, list_devices,
    mount_item_blocking, unmount_item_blocking, usage_summary,
};
use std::time::Duration;

#[test]
fn temporary_directory_reports_usage() {
    let dir = tempfile::tempdir().unwrap();
    let usage = filesystem_usage(dir.path().to_str().unwrap()).expect("usage for temp dir");
    assert!(
        usage.size > 0,
        "filesystem size should be positive: {usage:?}"
    );
    assert!(usage.free <= usage.size);
    assert!(usage.used <= usage.size);
    assert_eq!(
        usage.used + usage.free,
        usage.size,
        "used + free = size: {usage:?}"
    );
    assert!(usage.filesystem_type.is_some(), "fs type should be known");
    assert!(!usage.read_only, "temp dir filesystem is normally writable");

    let uri = format!("file://{}", dir.path().to_str().unwrap());
    let via_uri = filesystem_usage(&uri).expect("usage via URI");
    assert_eq!(via_uri.size, usage.size);
    assert!(usage_summary(dir.path().to_str().unwrap()).is_some());

    // A missing path yields a GIO error, not a panic.
    let missing = filesystem_usage("/definitely/not/here/hyprfiles");
    assert!(
        matches!(missing, Err(DeviceError::Gio(_))),
        "got {missing:?}"
    );
}

#[test]
fn listing_devices_does_not_panic() {
    let devices = list_devices();
    for item in &devices {
        assert!(!item.id.is_empty());
        assert!(!item.name.is_empty());
        if item.kind == DeviceKind::Volume {
            assert!(item.id.starts_with("volume:"));
            if item.is_mounted {
                assert!(item.mount_uri.is_some());
                assert!(item.open_uri().is_some());
            }
        } else {
            assert!(item.id.starts_with("mount:"));
            assert!(item.mount_uri.is_some());
        }
    }
    // ids are unique.
    let mut ids: Vec<&str> = devices.iter().map(|d| d.id.as_str()).collect();
    ids.sort_unstable();
    let before = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), before, "device ids must be unique");
}

#[test]
fn invalid_device_operations_fail_cleanly() {
    match mount_item_blocking("volume:does-not-exist", Duration::from_millis(200)) {
        Err(DeviceError::NotFound(_)) => {}
        other => panic!("expected NotFound, got {other:?}"),
    }
    match unmount_item_blocking(
        "mount:file:///definitely/not/mounted",
        false,
        Duration::from_millis(200),
    ) {
        Err(DeviceError::NotFound(_)) => {}
        other => panic!("expected NotFound, got {other:?}"),
    }
    match eject_item_blocking("volume:does-not-exist", Duration::from_millis(200)) {
        Err(DeviceError::NotFound(_)) => {}
        other => panic!("expected NotFound, got {other:?}"),
    }
    // Unknown/misuse should never panic even when the id has a volume prefix.
    match unmount_item_blocking(
        "volume:name:NoSuchVolume",
        false,
        Duration::from_millis(200),
    ) {
        Err(DeviceError::NotFound(_)) => {}
        other => panic!("expected NotFound, got {other:?}"),
    }
}
