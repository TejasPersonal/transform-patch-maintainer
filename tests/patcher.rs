use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use transform_patch_maintainer::{
    ErrorFileKind, IoOperation, LiveState, Patcher, SyncError, Transformed,
};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Minimal temporary directory helper that avoids adding dev-dependencies.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("tpm-test-{pid}-{id}-{name}"));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn patcher(&self) -> Patcher {
        Patcher::new(
            self.path.join("target.txt"),
            self.path.join("snapshot.txt"),
            self.path.join("modified.txt"),
        )
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct DummyError(&'static str);

impl fmt::Display for DummyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DummyError {}

#[test]
fn initial_sync_update_creates_snapshots_and_writes_target() {
    let dir = TempDir::new("initial-update");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"original").unwrap();

    patcher
        .sync(
            |input| {
                assert_eq!(input.target.path, patcher.target);
                assert_eq!(input.target.content, b"original");
                assert!(input.snapshot.is_none());
                assert_eq!(input.base().path, patcher.target);
                assert_eq!(input.base().content, b"original");
                assert_eq!(input.live().path, patcher.target);
                assert_eq!(input.live().content, b"original");
                Ok::<_, DummyError>(Transformed::Update(b"patched".to_vec()))
            },
            LiveState::Any,
        )
        .unwrap();

    assert_eq!(fs::read(&patcher.target).unwrap(), b"patched");
    assert_eq!(fs::read(&patcher.snapshot).unwrap(), b"original");
    assert_eq!(fs::read(&patcher.modified_snapshot).unwrap(), b"patched");
}

#[test]
fn subsequent_sync_any_uses_snapshot_as_base_and_updates() {
    let dir = TempDir::new("subsequent-update");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"v1").unwrap();

    patcher
        .sync(
            |_| Ok::<_, DummyError>(Transformed::Update(b"v1-patched".to_vec())),
            LiveState::Any,
        )
        .unwrap();

    patcher
        .sync(
            |input| {
                assert_eq!(input.target.path, patcher.target);
                assert_eq!(input.target.content, b"v1-patched");
                let snapshot = input.snapshot.expect("snapshot should be present");
                assert_eq!(snapshot.path, patcher.snapshot);
                assert_eq!(snapshot.content, b"v1");
                assert_eq!(input.base().path, patcher.snapshot);
                assert_eq!(input.base().content, b"v1");
                assert_eq!(input.live().path, patcher.target);
                assert_eq!(input.live().content, b"v1-patched");
                Ok::<_, DummyError>(Transformed::Update(b"v1-patched-2".to_vec()))
            },
            LiveState::Any,
        )
        .unwrap();

    assert_eq!(fs::read(&patcher.target).unwrap(), b"v1-patched-2");
    assert_eq!(fs::read(&patcher.snapshot).unwrap(), b"v1");
    assert_eq!(
        fs::read(&patcher.modified_snapshot).unwrap(),
        b"v1-patched-2"
    );
}

#[test]
fn external_edit_causes_any_to_treat_live_as_changed() {
    let dir = TempDir::new("external-edit");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"v1").unwrap();

    patcher
        .sync(
            |_| Ok::<_, DummyError>(Transformed::Update(b"v1-patched".to_vec())),
            LiveState::Any,
        )
        .unwrap();

    // Simulate an external edit to the target file.
    fs::write(&patcher.target, b"external").unwrap();

    patcher
        .sync(
            |input| {
                assert_eq!(input.target.path, patcher.target);
                assert_eq!(input.target.content, b"external");
                assert!(input.snapshot.is_none());
                assert_eq!(input.base().path, patcher.target);
                assert_eq!(input.base().content, b"external");
                assert_eq!(input.live().path, patcher.target);
                assert_eq!(input.live().content, b"external");
                Ok::<_, DummyError>(Transformed::Update(b"external-patched".to_vec()))
            },
            LiveState::Any,
        )
        .unwrap();

    assert_eq!(fs::read(&patcher.target).unwrap(), b"external-patched");
    assert_eq!(fs::read(&patcher.snapshot).unwrap(), b"external");
    assert_eq!(
        fs::read(&patcher.modified_snapshot).unwrap(),
        b"external-patched"
    );
}

#[test]
fn sync_restore_when_unchanged_reverts_target_and_removes_snapshots() {
    let dir = TempDir::new("sync-restore-same");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"original").unwrap();

    patcher
        .sync(
            |_| Ok::<_, DummyError>(Transformed::Update(b"patched".to_vec())),
            LiveState::Any,
        )
        .unwrap();

    patcher
        .sync(
            |input| {
                assert_eq!(input.target.path, patcher.target);
                assert_eq!(input.target.content, b"patched");
                let snapshot = input.snapshot.expect("snapshot should be present");
                assert_eq!(snapshot.path, patcher.snapshot);
                assert_eq!(snapshot.content, b"original");
                assert_eq!(input.base().path, patcher.snapshot);
                assert_eq!(input.base().content, b"original");
                assert_eq!(input.live().path, patcher.target);
                assert_eq!(input.live().content, b"patched");
                Ok::<_, DummyError>(Transformed::<Vec<u8>>::Restore)
            },
            LiveState::Same,
        )
        .unwrap();

    assert_eq!(fs::read(&patcher.target).unwrap(), b"original");
    assert!(!patcher.snapshot.exists());
    assert!(!patcher.modified_snapshot.exists());
}

#[test]
fn sync_retain_when_unchanged_keeps_files_intact() {
    let dir = TempDir::new("sync-retain-same");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"original").unwrap();

    patcher
        .sync(
            |_| Ok::<_, DummyError>(Transformed::Update(b"patched".to_vec())),
            LiveState::Any,
        )
        .unwrap();

    patcher
        .sync(
            |input| {
                assert_eq!(input.target.path, patcher.target);
                assert_eq!(input.target.content, b"patched");
                let snapshot = input.snapshot.expect("snapshot should be present");
                assert_eq!(snapshot.path, patcher.snapshot);
                assert_eq!(snapshot.content, b"original");
                assert_eq!(input.base().path, patcher.snapshot);
                assert_eq!(input.base().content, b"original");
                assert_eq!(input.live().path, patcher.target);
                assert_eq!(input.live().content, b"patched");
                Ok::<_, DummyError>(Transformed::<Vec<u8>>::Retain)
            },
            LiveState::Any,
        )
        .unwrap();

    assert_eq!(fs::read(&patcher.target).unwrap(), b"patched");
    assert_eq!(fs::read(&patcher.snapshot).unwrap(), b"original");
    assert_eq!(fs::read(&patcher.modified_snapshot).unwrap(), b"patched");
}

#[test]
fn sync_retain_or_restore_when_changed_discards_snapshots_and_keeps_target() {
    for result_variant in [false, true] {
        let label = if result_variant {
            "restore-changed"
        } else {
            "retain-changed"
        };
        let dir = TempDir::new(label);
        let patcher = dir.patcher();
        fs::write(&patcher.target, b"original").unwrap();

        patcher
            .sync(
                |_| Ok::<_, DummyError>(Transformed::Update(b"patched".to_vec())),
                LiveState::Any,
            )
            .unwrap();

        fs::write(&patcher.target, b"user-edit").unwrap();

        patcher
            .sync(
                |input| {
                    assert_eq!(input.target.path, patcher.target);
                    assert_eq!(input.target.content, b"user-edit");
                    assert!(input.snapshot.is_none());
                    assert_eq!(input.base().path, patcher.target);
                    assert_eq!(input.base().content, b"user-edit");
                    assert_eq!(input.live().path, patcher.target);
                    assert_eq!(input.live().content, b"user-edit");
                    if result_variant {
                        Ok::<_, DummyError>(Transformed::<Vec<u8>>::Restore)
                    } else {
                        Ok::<_, DummyError>(Transformed::<Vec<u8>>::Retain)
                    }
                },
                LiveState::Any,
            )
            .unwrap();

        assert_eq!(fs::read(&patcher.target).unwrap(), b"user-edit");
        assert!(!patcher.snapshot.exists());
        assert!(!patcher.modified_snapshot.exists());
    }
}

#[test]
fn restore_reverts_target_and_discards_snapshots() {
    let dir = TempDir::new("explicit-restore");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"original").unwrap();

    patcher
        .sync(
            |_| Ok::<_, DummyError>(Transformed::Update(b"patched".to_vec())),
            LiveState::Any,
        )
        .unwrap();

    patcher.restore().unwrap();

    assert_eq!(fs::read(&patcher.target).unwrap(), b"original");
    assert!(!patcher.snapshot.exists());
    assert!(!patcher.modified_snapshot.exists());
}

#[test]
fn discard_snapshots_is_idempotent_when_missing() {
    let dir = TempDir::new("discard-missing");
    let patcher = dir.patcher();

    patcher.discard_snapshots().unwrap();
    patcher.discard_snapshots().unwrap();
}

#[test]
fn sync_propagates_transform_error_without_modifying_files() {
    let dir = TempDir::new("transform-error");
    let patcher = dir.patcher();
    fs::write(&patcher.target, b"original").unwrap();

    let err = patcher
        .sync(
            |_| Err::<Transformed<Vec<u8>>, _>(DummyError("boom")),
            LiveState::Any,
        )
        .unwrap_err();

    match err {
        SyncError::Transform(inner) => assert_eq!(inner, DummyError("boom")),
        other => panic!("expected Transform error, got {other:?}"),
    }

    assert_eq!(fs::read(&patcher.target).unwrap(), b"original");
    assert!(!patcher.snapshot.exists());
    assert!(!patcher.modified_snapshot.exists());
}

#[test]
fn sync_reports_contextual_io_error_when_target_is_missing() {
    let dir = TempDir::new("missing-target");
    let patcher = dir.patcher();

    let err = patcher
        .sync(
            |_| Ok::<_, DummyError>(Transformed::Update(b"x".to_vec())),
            LiveState::Any,
        )
        .unwrap_err();

    match err {
        SyncError::Io(io_err) => {
            assert_eq!(io_err.operation, IoOperation::Read);
            assert_eq!(io_err.file.kind, ErrorFileKind::Target);
            assert_eq!(io_err.file.path, patcher.target);
            assert_eq!(io_err.source.kind(), io::ErrorKind::NotFound);
        }
        other => panic!("expected Io error, got {other:?}"),
    }
}
