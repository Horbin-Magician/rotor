//! A profile-scoped file lock. A repeat launch exits without notifying the
//! running application, so it cannot interrupt an active tool or open settings.
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

pub enum Instance {
    Primary(InstanceGuard),
    AlreadyRunning,
}

pub struct InstanceGuard {
    lock: File,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // A concurrent process launch can briefly hold another descriptor.
        // Unlock now and keep the same file so all launches lock the same inode.
        if let Err(error) = self.lock.unlock() {
            log::warn!("Failed to release the instance lock: {error}");
        }
    }
}

impl InstanceGuard {
    pub fn acquire(directory: &Path) -> io::Result<Instance> {
        Self::acquire_mode(directory, None)
    }

    pub fn acquire_after_exit(directory: &Path, timeout: Duration) -> io::Result<Instance> {
        Self::acquire_mode(directory, Some(timeout))
    }

    fn acquire_mode(directory: &Path, wait: Option<Duration>) -> io::Result<Instance> {
        fs::create_dir_all(directory)?;
        let directory = directory.canonicalize()?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join(".native-instance.lock"))?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Instance::Primary(Self { lock: file })),
                Err(TryLockError::Error(error)) => return Err(error),
                Err(TryLockError::WouldBlock) => {
                    let Some(timeout) = wait else {
                        return Ok(Instance::AlreadyRunning);
                    };
                    let remaining = timeout.saturating_sub(start.elapsed());
                    if remaining.is_zero() {
                        return Err(io::Error::new(
                            io::ErrorKind::WouldBlock,
                            "existing instance did not exit before the deadline",
                        ));
                    }
                    thread::sleep(remaining.min(Duration::from_millis(50)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_launch_is_silent_until_the_primary_exits() {
        let directory = tempfile::tempdir().unwrap();
        let Instance::Primary(primary) = InstanceGuard::acquire(directory.path()).unwrap() else {
            panic!("expected primary");
        };
        assert!(!directory.path().join(".native-instance.json").exists());
        for _ in 0..2 {
            assert!(matches!(
                InstanceGuard::acquire(directory.path()).unwrap(),
                Instance::AlreadyRunning
            ));
        }
        drop(primary);
        assert!(matches!(
            InstanceGuard::acquire(directory.path()).unwrap(),
            Instance::Primary(_)
        ));
    }

    #[test]
    fn guard_releases_ownership_even_if_a_file_handle_is_still_open() {
        let directory = tempfile::tempdir().unwrap();
        let acquire = || InstanceGuard::acquire(directory.path()).unwrap();
        let Instance::Primary(primary) = acquire() else {
            panic!("expected primary");
        };
        // Model the duplicate descriptor that can exist while a child starts.
        let duplicate = primary.lock.try_clone().unwrap();
        drop(primary);
        let Instance::Primary(_next) = acquire() else {
            panic!("the previous guard retained ownership");
        };
        drop(duplicate);
        assert!(matches!(acquire(), Instance::AlreadyRunning));
    }

    #[test]
    fn restart_waits_for_lock_release() {
        let directory = tempfile::tempdir().unwrap();
        let Instance::Primary(primary) = InstanceGuard::acquire(directory.path()).unwrap() else {
            panic!("expected primary");
        };
        let path = directory.path().to_path_buf();
        let waiting =
            thread::spawn(move || InstanceGuard::acquire_after_exit(&path, Duration::from_secs(2)));
        thread::sleep(Duration::from_millis(100));
        assert!(!waiting.is_finished());
        drop(primary);
        assert!(matches!(
            waiting.join().unwrap().unwrap(),
            Instance::Primary(_)
        ));
    }

    #[test]
    fn restart_timeout_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let Instance::Primary(_primary) = InstanceGuard::acquire(directory.path()).unwrap() else {
            panic!("expected primary");
        };
        assert!(matches!(
            InstanceGuard::acquire_after_exit(directory.path(), Duration::ZERO),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock
        ));
    }

    #[test]
    fn different_profiles_can_run_together() {
        let directory = tempfile::tempdir().unwrap();
        let Instance::Primary(_primary) = InstanceGuard::acquire(directory.path()).unwrap() else {
            panic!("expected primary");
        };
        assert!(matches!(
            InstanceGuard::acquire(&directory.path().join("other")).unwrap(),
            Instance::Primary(_)
        ));
    }
}
