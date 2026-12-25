use std::convert::Infallible;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use transform_patch_maintainer::{
    ErrorFileKind, IoOperation, Patcher, SyncError, Transform,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "transform-patch-maintainer-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    fn patcher(&self) -> Patcher {
        Patcher::new(
            self.path("target.txt"),
            self.path("snapshot.txt"),
            self.path("modified.txt"),
        )
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct TestError(&'static str);

impl fmt::Display for TestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for TestError {}

fn read_bytes(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap()
}

#[test]
fn first_sync_update_creates_snapshots_and_patches_target() {
    let dir = TempDir::new("first_update");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"original").unwrap();

    patcher
        .sync(|input| -> Result<Transform<Vec<u8>>, Infallible> {
            assert_eq!(input, b"original");
            Ok(Transform::Update(b"patched".to_vec()))
        })
        .unwrap();

    assert_eq!(read_bytes(&patcher.snapshot), b"original");
    assert_eq!(read_bytes(&patcher.modified_snapshot), b"patched");
    assert_eq!(read_bytes(&patcher.target), b"patched");
}

#[test]
fn first_sync_restore_discards_stale_snapshots_and_keeps_target() {
    let dir = TempDir::new("first_restore");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"current").unwrap();
    fs::write(&patcher.snapshot, b"stale_snapshot").unwrap();

    patcher
        .sync(|input| -> Result<Transform<Vec<u8>>, Infallible> {
            assert_eq!(input, b"current");
            Ok(Transform::Restore)
        })
        .unwrap();

    assert_eq!(read_bytes(&patcher.target), b"current");
    assert!(!patcher.snapshot.exists());
    assert!(!patcher.modified_snapshot.exists());
}

#[test]
fn first_sync_synced_discards_stale_snapshots_and_keeps_target() {
    let dir = TempDir::new("first_synced");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"current").unwrap();
    fs::write(&patcher.snapshot, b"stale_snapshot").unwrap();

    patcher
        .sync(|input| -> Result<Transform<Vec<u8>>, Infallible> {
            assert_eq!(input, b"current");
            Ok(Transform::Synced)
        })
        .unwrap();

    assert_eq!(read_bytes(&patcher.target), b"current");
    assert!(!patcher.snapshot.exists());
    assert!(!patcher.modified_snapshot.exists());
}

#[test]
fn subsequent_sync_passes_snapshot_and_updates_patch() {
    let dir = TempDir::new("subsequent_update");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"original").unwrap();

    patcher
        .sync(|_| -> Result<Transform<Vec<u8>>, Infallible> {
            Ok(Transform::Update(b"patch_v1".to_vec()))
        })
        .unwrap();

    patcher
        .sync(|input| -> Result<Transform<Vec<u8>>, Infallible> {
            assert_eq!(input, b"original");
            Ok(Transform::Update(b"patch_v2".to_vec()))
        })
        .unwrap();

    assert_eq!(read_bytes(&patcher.snapshot), b"original");
    assert_eq!(read_bytes(&patcher.modified_snapshot), b"patch_v2");
    assert_eq!(read_bytes(&patcher.target), b"patch_v2");
}

#[test]
fn subsequent_sync_same_update_or_synced_is_noop() {
    let dir = TempDir::new("subsequent_noop");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"original").unwrap();

    patcher
        .sync(|_| -> Result<Transform<Vec<u8>>, Infallible> {
            Ok(Transform::Update(b"patched".to_vec()))
        })
        .unwrap();

    patcher
        .sync(|input| -> Result<Transform<Vec<u8>>, Infallible> {
            assert_eq!(input, b"original");
            Ok(Transform::Update(b"patched".to_vec()))
        })
        .unwrap();

    assert_eq!(read_bytes(&patcher.snapshot), b"original");
    assert_eq!(read_bytes(&patcher.modified_snapshot), b"patched");
    assert_eq!(read_bytes(&patcher.target), b"patched");

    patcher
        .sync(|input| -> Result<Transform<Vec<u8>>, Infallible> {
            assert_eq!(input, b"original");
            Ok(Transform::Synced)
        })
        .unwrap();

    assert_eq!(read_bytes(&patcher.snapshot), b"original");
    assert_eq!(read_bytes(&patcher.modified_snapshot), b"patched");
    assert_eq!(read_bytes(&patcher.target), b"patched");
}

#[test]
fn subsequent_sync_restore_reverts_target_and_removes_snapshots() {
    let dir = TempDir::new("subsequent_restore");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"original").unwrap();

    patcher
        .sync(|_| -> Result<Transform<Vec<u8>>, Infallible> {
            Ok(Transform::Update(b"patched".to_vec()))
        })
        .unwrap();

    patcher
        .sync(|input| -> Result<Transform<Vec<u8>>, Infallible> {
            assert_eq!(input, b"original");
            Ok(Transform::Restore)
        })
        .unwrap();

    assert_eq!(read_bytes(&patcher.target), b"original");
    assert!(!patcher.snapshot.exists());
    assert!(!patcher.modified_snapshot.exists());
}

#[test]
fn external_edit_rebaselines_snapshot_on_update() {
    let dir = TempDir::new("external_update");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"original").unwrap();

    patcher
        .sync(|_| -> Result<Transform<Vec<u8>>, Infallible> {
            Ok(Transform::Update(b"patched_v1".to_vec()))
        })
        .unwrap();

    fs::write(&patcher.target, b"external_edit").unwrap();

    patcher
        .sync(|input| -> Result<Transform<Vec<u8>>, Infallible> {
            assert_eq!(input, b"external_edit");
            Ok(Transform::Update(b"patched_v2".to_vec()))
        })
        .unwrap();

    assert_eq!(read_bytes(&patcher.snapshot), b"external_edit");
    assert_eq!(read_bytes(&patcher.modified_snapshot), b"patched_v2");
    assert_eq!(read_bytes(&patcher.target), b"patched_v2");
}

#[test]
fn external_edit_with_restore_or_synced_discards_snapshots() {
    for (label, variant) in [("external_restore", false), ("external_synced", true)] {
        let dir = TempDir::new(label);
        let patcher = dir.patcher();
        fs::write(&patcher.target, b"original").unwrap();

        patcher
            .sync(|_| -> Result<Transform<Vec<u8>>, Infallible> {
                Ok(Transform::Update(b"patched".to_vec()))
            })
            .unwrap();

        fs::write(&patcher.target, b"external_edit").unwrap();

        patcher
            .sync(|input| -> Result<Transform<Vec<u8>>, Infallible> {
                assert_eq!(input, b"external_edit");
                if variant {
                    Ok(Transform::Synced)
                } else {
                    Ok(Transform::Restore)
                }
            })
            .unwrap();

        assert_eq!(read_bytes(&patcher.target), b"external_edit");
        assert!(!patcher.snapshot.exists());
        assert!(!patcher.modified_snapshot.exists());
    }
}

#[test]
fn restore_reverts_target_and_removes_snapshots() {
    let dir = TempDir::new("explicit_restore");
    let patcher = dir.patcher();
    fs::write(&patcher.snapshot, b"original").unwrap();
    fs::write(&patcher.modified_snapshot, b"patched").unwrap();
    fs::write(&patcher.target, b"anything").unwrap();

    patcher.restore().unwrap();

    assert_eq!(read_bytes(&patcher.target), b"original");
    assert!(!patcher.snapshot.exists());
    assert!(!patcher.modified_snapshot.exists());
}

#[test]
fn discard_snapshots_ignores_missing_files_and_keeps_target() {
    let dir = TempDir::new("discard_snapshots");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"keep_me").unwrap();

    patcher.discard_snapshots().unwrap();

    fs::write(&patcher.snapshot, b"snap").unwrap();
    patcher.discard_snapshots().unwrap();

    assert_eq!(read_bytes(&patcher.target), b"keep_me");
    assert!(!patcher.snapshot.exists());
    assert!(!patcher.modified_snapshot.exists());
}

#[test]
fn sync_missing_target_returns_io_error() {
    let dir = TempDir::new("missing_target");
    let patcher = dir.patcher();

    let err = patcher
        .sync(|_| -> Result<Transform<Vec<u8>>, Infallible> {
            unreachable!("transform should not be called when target is missing")
        })
        .unwrap_err();

    match err {
        SyncError::Io(io_err) => {
            assert_eq!(io_err.operation, IoOperation::Read);
            assert_eq!(io_err.file.kind, ErrorFileKind::Target);
            assert_eq!(io_err.file.path, patcher.target);
            assert_eq!(io_err.source.kind(), io::ErrorKind::NotFound);
        }
        other => panic!("expected SyncError::Io, got {other:?}"),
    }
}

#[test]
fn sync_missing_snapshot_when_target_matches_modified_returns_io_error() {
    let dir = TempDir::new("missing_snapshot_sync");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"patched").unwrap();
    fs::write(&patcher.modified_snapshot, b"patched").unwrap();

    let err = patcher
        .sync(|_| -> Result<Transform<Vec<u8>>, Infallible> {
            unreachable!("transform should not be called when snapshot is missing")
        })
        .unwrap_err();

    match err {
        SyncError::Io(io_err) => {
            assert_eq!(io_err.operation, IoOperation::Read);
            assert_eq!(io_err.file.kind, ErrorFileKind::Snapshot);
            assert_eq!(io_err.file.path, patcher.snapshot);
            assert_eq!(io_err.source.kind(), io::ErrorKind::NotFound);
        }
        other => panic!("expected SyncError::Io, got {other:?}"),
    }
}

#[test]
fn restore_missing_snapshot_returns_io_error() {
    let dir = TempDir::new("missing_snapshot_restore");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"current").unwrap();

    let io_err = patcher.restore().unwrap_err();

    assert_eq!(io_err.operation, IoOperation::Read);
    assert_eq!(io_err.file.kind, ErrorFileKind::Snapshot);
    assert_eq!(io_err.file.path, patcher.snapshot);
    assert_eq!(io_err.source.kind(), io::ErrorKind::NotFound);
    assert_eq!(read_bytes(&patcher.target), b"current");
}

#[test]
fn sync_transform_error_propagates_without_mutating_files() {
    let dir = TempDir::new("transform_error");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"original").unwrap();

    let err = patcher
        .sync(|_| -> Result<Transform<Vec<u8>>, TestError> { Err(TestError("boom")) })
        .unwrap_err();

    match err {
        SyncError::Transform(inner) => assert_eq!(inner, TestError("boom")),
        other => panic!("expected SyncError::Transform, got {other:?}"),
    }

    assert_eq!(read_bytes(&patcher.target), b"original");
    assert!(!patcher.snapshot.exists());
    assert!(!patcher.modified_snapshot.exists());

    // Also verify no mutation on subsequent sync when snapshots already exist.
    patcher
        .sync(|_| -> Result<Transform<Vec<u8>>, Infallible> {
            Ok(Transform::Update(b"patched".to_vec()))
        })
        .unwrap();

    let err = patcher
        .sync(|input| -> Result<Transform<Vec<u8>>, TestError> {
            assert_eq!(input, b"original");
            Err(TestError("boom again"))
        })
        .unwrap_err();

    match err {
        SyncError::Transform(inner) => assert_eq!(inner, TestError("boom again")),
        other => panic!("expected SyncError::Transform, got {other:?}"),
    }

    assert_eq!(read_bytes(&patcher.snapshot), b"original");
    assert_eq!(read_bytes(&patcher.modified_snapshot), b"patched");
    assert_eq!(read_bytes(&patcher.target), b"patched");
}
