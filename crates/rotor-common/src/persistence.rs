use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

/// Replace one file only after its complete contents have been written and
/// flushed. A failed write/rename leaves the original file untouched.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_impl(path, false, |file| file.write_all(bytes))
}

pub fn atomic_write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_private_with(path, |file| file.write_all(bytes))
}

/// Stream large private artifacts without allocating a second in-memory copy.
pub fn atomic_write_private_with(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    atomic_write_impl(path, true, write)
}

fn atomic_write_impl(
    path: &Path,
    private: bool,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "file has no parent directory")
    })?;
    fs::create_dir_all(parent)?;
    for _ in 0..16 {
        let mut name = OsString::from(".");
        name.push(
            path.file_name()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "file has no name"))?,
        );
        name.push(format!(
            ".{}.{}.tmp",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        let temporary = parent.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let mut file = match options.open(&temporary) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let result = (|| {
            write(&mut file)?;
            file.sync_all()?;
            drop(file);
            commit_temp_file(&temporary, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        return result;
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "temporary file collision limit reached",
    ))
}

/// Commit a finished, closed file from the destination directory. Both supported
/// platforms replace an existing file on rename without deleting it first.
pub fn commit_temp_file(temp: &Path, output: &Path) -> io::Result<()> {
    fs::rename(temp, output)
}

/// Call after acquiring the profile instance guard, before starting any writers.
/// Never sweep an arbitrary user-selected export directory.
pub fn cleanup_profile_temporaries(profile: &Path) {
    for relative in ["", "pins", "pins/images", ".search-index"] {
        let mut parent = profile.to_path_buf();
        if Path::new(relative).iter().any(|component| {
            parent.push(component);
            !fs::symlink_metadata(&parent).is_ok_and(|m| m.file_type().is_dir())
        }) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&parent) else {
            continue;
        };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some(stem) = name.strip_prefix('.').and_then(|v| v.strip_suffix(".tmp")) else {
                continue;
            };
            let mut parts = stem.rsplitn(3, '.');
            let (Some(seq), Some(pid), Some(target)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if seq.parse::<u64>().is_err() || pid.parse::<u32>().is_err() {
                continue;
            }
            let managed = match relative {
                "" => matches!(target, "config.toml" | "search-usage.json"),
                "pins" => target == "record.toml",
                "pins/images" => target
                    .strip_suffix(".png")
                    .is_some_and(|v| v.parse::<u32>().is_ok()),
                ".search-index" => target
                    .strip_suffix(".idx")
                    .is_some_and(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit())),
                _ => false,
            };
            if managed
                && entry.file_type().is_ok_and(|t| t.is_file())
                && entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|m| m.elapsed().ok())
                    .is_some_and(|age| age.as_secs() >= 86400)
            {
                if let Err(error) = fs::remove_file(entry.path()) {
                    log::warn!(
                        "Cannot remove stale temporary file {}: {error}",
                        entry.path().display()
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_preserves_other_writers_and_cleanup_only_removes_old_managed_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let other_pid = std::process::id().wrapping_add(1);
        let stale = directory
            .path()
            .join(format!(".config.toml.{other_pid}.7.tmp"));
        let own = directory
            .path()
            .join(format!(".config.toml.{}.999.tmp", std::process::id()));
        let unrelated = directory
            .path()
            .join(format!(".other.toml.{other_pid}.0.tmp"));
        let longer_name = directory
            .path()
            .join(format!(".config.toml.bak.{other_pid}.0.tmp"));
        for file in [&stale, &own, &unrelated, &longer_name] {
            fs::write(file, b"leftover").unwrap();
        }
        atomic_write(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert!(stale.exists());
        cleanup_profile_temporaries(directory.path());
        assert!(stale.exists());
        fs::File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(90000))
            .unwrap();
        cleanup_profile_temporaries(directory.path());
        assert!(!stale.exists());
        for kept in [&own, &unrelated, &longer_name] {
            assert_eq!(fs::read(kept).unwrap(), b"leftover");
        }
        // A failed replacement leaves stale files for the next success.
        let blocked = directory.path().join("blocked.toml");
        let blocked_stale = directory
            .path()
            .join(format!(".blocked.toml.{other_pid}.7.tmp"));
        fs::write(&blocked_stale, b"leftover").unwrap();
        fs::create_dir(&blocked).unwrap();
        assert!(atomic_write(&blocked, b"new").is_err());
        assert_eq!(fs::read(&blocked_stale).unwrap(), b"leftover");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 6);
    }

    #[test]
    fn concurrent_process_commit_cannot_remove_in_progress_temporary() {
        const FIXTURE: &str = "ROTOR_TEST_CONCURRENT_ATOMIC_WRITE";
        const TEST_NAME: &str = concat!(
            "persistence::tests::",
            "concurrent_process_commit_cannot_remove_in_progress_temporary"
        );
        if let Some(dir) = std::env::var_os(FIXTURE) {
            assert_eq!(
                fs::canonicalize(dir).unwrap(),
                fs::canonicalize(".").unwrap()
            );
            atomic_write(Path::new("./export.png"), b"second").unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("export.png");
        atomic_write_private_with(&target, |file| {
            file.write_all(b"first")?;
            let child = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", TEST_NAME])
                .current_dir(dir.path())
                .env(FIXTURE, dir.path())
                .output()?;
            assert!(child.status.success(), "{child:?}");
            assert_eq!(fs::read(&target)?, b"second");
            Ok(())
        })
        .unwrap();
        assert_eq!(fs::read(target).unwrap(), b"first");
    }

    #[test]
    fn failed_commit_keeps_original_destination() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("output.mp4");
        fs::write(&dest, b"old").unwrap();
        let temp = dir.path().join("finished");
        assert!(commit_temp_file(&temp, &dest).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        fs::write(&temp, b"new").unwrap();
        commit_temp_file(&temp, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new");
    }

    #[cfg(unix)]
    #[test]
    fn private_replacements_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("private.json");
        fs::write(&path, b"old").unwrap();
        atomic_write_private(&path, b"new").unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read(path).unwrap(), b"new");
    }
}
