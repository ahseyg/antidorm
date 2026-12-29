//! Best-effort visibility only. The OS power request never depends on this file.
use crate::state::StateContext;
use std::fs::{self, File, TryLockError};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn prefix(ctx: &StateContext) -> String {
    format!("fg-{}-", ctx.instance.as_deref().unwrap_or_default())
}

pub struct Marker {
    lock: File,
    path: PathBuf,
}

impl Drop for Marker {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

// Publish only after locking, so a concurrent status cannot mistake a new
// marker for one left behind by a terminated wrapper. No command data is stored.
pub fn register() -> Option<Marker> {
    let ctx = StateContext::from_env().ok()?;
    ctx.ensure_dir().ok()?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let name = format!("{}{}-{nonce}", prefix(&ctx), std::process::id());
    let pending = ctx.state_dir.join(format!("{name}.tmp"));
    let file = File::create_new(&pending).ok()?;
    let mut marker = Marker {
        lock: file,
        path: pending,
    };
    marker.lock.try_lock().ok()?;
    let path = ctx.state_dir.join(format!("{name}.lock"));
    fs::rename(&marker.path, &path).ok()?;
    marker.path = path;
    Some(marker)
}

fn matches_marker(name: &str, prefix: &str) -> bool {
    let Some((pid, nonce)) = name
        .strip_prefix(prefix)
        .and_then(|s| s.strip_suffix(".lock"))
        .and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    [pid, nonce]
        .iter()
        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

pub fn count(ctx: &StateContext) -> usize {
    let Ok(entries) = fs::read_dir(&ctx.state_dir) else {
        return 0;
    };
    let prefix = prefix(ctx);
    let mut active = 0;
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|n| matches_marker(n, &prefix))
            || !entry.file_type().is_ok_and(|ty| ty.is_file())
        {
            continue;
        }
        let Ok(file) = File::open(entry.path()) else {
            continue;
        };
        // Shared probes never count one another as active holds.
        match file.try_lock_shared() {
            Err(TryLockError::WouldBlock) => active += 1,
            Ok(()) if file.metadata().is_ok_and(|m| m.len() == 0) => {
                let _ = fs::remove_file(entry.path());
            }
            _ => {}
        }
    }
    active
}

#[test]
fn marker_matching_is_instance_scoped() {
    assert!(matches_marker("fg-demo-42-123.lock", "fg-demo-"));
    assert!(!matches_marker("fg-demo-1-42-123.lock", "fg-demo-"));
    assert!(!matches_marker("fg-demo-42-123.tmp", "fg-demo-"));
    assert!(!matches_marker("fg-demo-not-ours.lock", "fg-demo-"));
}
