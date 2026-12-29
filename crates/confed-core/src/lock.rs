//! Advisory workspace lock, so two confed processes cannot fight over the same
//! directory. It protects against concurrent confed runs, not against an editor
//! saving a file mid-push — that is handled by hashing at plan time.

use crate::error::{ConfedError, Result};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, Write};
use std::path::Path;

/// The lock file's name, in the workspace root.
pub const LOCK_FILENAME: &str = ".confed.lock";

/// Held for the duration of a mutating command; released on drop.
///
/// The operating system releases it however the holder exits, so a crash leaves nothing
/// to clean up. The file stays behind and by itself locks nothing.
#[derive(Debug)]
pub struct WorkspaceLock {
    _file: File,
}

impl WorkspaceLock {
    /// Take the lock, or explain who holds it.
    ///
    /// # Errors
    ///
    /// Fails when another process holds the lock, or the file cannot be opened or
    /// locked.
    pub fn acquire(dir: &Path) -> Result<Self> {
        let path = dir.join(LOCK_FILENAME);
        let opened = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            // never truncated or removed, so every process locks the same file (ADR-0021#d48)
            .truncate(false)
            .open(&path);
        let mut file =
            opened.map_err(|e| ConfedError::io(format!("opening {}", path.display()), e))?;
        // a child about to exec briefly keeps a copy of the lock (SPEC-0005#s8)
        let mut attempt = file.try_lock();
        for _ in 0..10 {
            if !matches!(attempt, Err(TryLockError::WouldBlock)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            attempt = file.try_lock();
        }
        match attempt {
            Ok(()) => {
                let _ = file.set_len(0);
                let _ = file.rewind();
                let _ = writeln!(file, "{}", std::process::id());
                let _ = file.flush();
                Ok(Self { _file: file })
            }
            Err(TryLockError::WouldBlock) => {
                let message = match read_holder(&mut file) {
                    Some(pid) => {
                        format!("another confed process (pid {pid}) is using this directory")
                    }
                    None => "another confed process is using this directory".to_string(),
                };
                Err(ConfedError::state_with_hint(
                    message,
                    "wait for it to finish; the lock is released the moment it exits",
                ))
            }
            Err(TryLockError::Error(e)) => {
                Err(ConfedError::io(format!("locking {}", path.display()), e))
            }
        }
    }
}

fn read_holder(file: &mut File) -> Option<u32> {
    let mut buf = String::new();
    file.rewind().ok()?;
    file.read_to_string(&mut buf).ok()?;
    buf.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // a child about to exec briefly keeps a copy of the lock (SPEC-0005#s8)
    static SERIAL: Mutex<()> = Mutex::new(());

    #[test]
    fn the_lock_is_exclusive_and_released_on_drop() {
        let _serial = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir().unwrap();
        let lock = WorkspaceLock::acquire(dir.path()).unwrap();

        let err = WorkspaceLock::acquire(dir.path()).unwrap_err();
        assert_eq!(err.exit_code(), crate::error::ExitCode::State);
        assert!(err.to_string().contains("another confed process"));
        assert!(err.hint().unwrap().contains("wait for it"));

        drop(lock);
        assert!(WorkspaceLock::acquire(dir.path()).is_ok());
    }

    #[test]
    fn a_leftover_lock_file_does_not_wedge_the_workspace() {
        let _serial = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir().unwrap();
        for leftover in ["0\n", "999999\n", "garbage", ""] {
            std::fs::write(dir.path().join(LOCK_FILENAME), leftover).unwrap();
            assert!(
                WorkspaceLock::acquire(dir.path()).is_ok(),
                "left over: {leftover:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_held_by_another_process_is_refused_until_it_exits() {
        let _serial = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOCK_FILENAME);
        std::fs::write(&path, "").unwrap();
        // `-o` keeps the lock from the child `sleep` (SPEC-0005#s8)
        let Ok(mut holder) = std::process::Command::new("flock")
            .arg("-o")
            .arg(&path)
            .args(["sleep", "10"])
            // the harness waits for every holder of the test's output (SPEC-0005#s9)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            return;
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while WorkspaceLock::acquire(dir.path()).is_ok() {
            assert!(
                std::time::Instant::now() < deadline,
                "the other process never took the lock"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let err = WorkspaceLock::acquire(dir.path()).unwrap_err();
        assert!(err.to_string().contains("another confed process"), "{err}");

        holder.kill().unwrap();
        holder.wait().unwrap();
        // a child about to exec briefly keeps a copy of the lock (SPEC-0005#s8)
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while WorkspaceLock::acquire(dir.path()).is_err() {
            assert!(
                std::time::Instant::now() < deadline,
                "released when the holder died"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
