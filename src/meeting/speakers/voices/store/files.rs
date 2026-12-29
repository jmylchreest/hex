//! A stage contains a complete encrypted library. Erase and recovery
//! must also cover stages abandoned by abrupt process termination.
use super::*;
use std::fs::{self, File};
use std::io::{self, ErrorKind};

fn stages(path: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let parent = path.parent().unwrap();
    let entries = match fs::read_dir(parent) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(found),
        result => result?,
    };
    let prefix = format!("{}.", path.file_name().unwrap().to_string_lossy());
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        // Exact format of durable::staging_path. Never glob unrelated files.
        if let Some((pid, seq)) = name
            .to_str()
            .and_then(|s| s.strip_prefix(&prefix))
            .and_then(|s| s.strip_suffix(".tmp"))
            .and_then(|s| s.split_once('.'))
            && pid.parse::<u32>().is_ok_and(|n| n.to_string() == pid)
            && seq.parse::<u64>().is_ok_and(|n| n.to_string() == seq)
        {
            found.push(entry.path());
        }
    }
    Ok(found)
}

// Refresh occasionally while the Lab is off, without enumerating the
// support directory on every UI frame. Always offer erase on I/O errors.
static ORPHANS: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
pub fn exists() -> bool {
    if present().unwrap_or(true) {
        return true;
    }
    let mut cache = ORPHANS.lock().unwrap();
    if let Some((checked, found)) = *cache
        && checked.elapsed() < Duration::from_secs(2)
    {
        return found;
    }
    let found = path()
        .and_then(|p| Ok(!stages(&p)?.is_empty()))
        .unwrap_or(true);
    *cache = Some((Instant::now(), found));
    found
}

fn lock(path: &Path, exclusive: bool) -> io::Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("enc.lock"))?;
    if exclusive {
        fs2::FileExt::lock_exclusive(&file)?;
    } else {
        fs2::FileExt::lock_shared(&file)?;
    }
    Ok(file)
}

pub(super) fn recover(path: &Path) -> Result<()> {
    if !stages(path)?.is_empty() {
        clean(path, false)?;
    }
    Ok(())
}

pub(in crate::meeting::speakers::voices) fn erase() -> Result<()> {
    clean(&path()?, true)
}
fn clean(path: &Path, erase: bool) -> Result<()> {
    let parent = path.parent().unwrap();
    if !parent.try_exists()? {
        return Ok(());
    }
    let _guard = lock(path, true)?;
    let mut files = stages(path)?;
    if erase {
        files.push(path.to_owned());
    }
    for file in files {
        match fs::remove_file(file) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    crate::durable::sync_directory(parent)?;
    *ORPHANS.lock().unwrap() = None;
    Ok(())
}

pub(in crate::meeting::speakers::voices) struct Prepared {
    // Drop the stage before releasing the shared lock on cancellation.
    staged: crate::durable::Staged,
    _guard: File,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::meeting::speakers::voices) enum Durability {
    Synced,
    Uncertain,
}

impl Prepared {
    pub(in crate::meeting::speakers::voices) fn stage(
        path: &Path,
        bytes: &[u8],
        session: Option<u64>,
    ) -> Result<Self> {
        let guard = lock(path, false)?;
        if session.is_some_and(|s| !indexing::current(s)) {
            return Err(eyre!("Voice recognition stopped"));
        }
        if path.is_symlink() {
            return Err(eyre!("Unexpected voice library link"));
        }
        Ok(Self {
            staged: crate::durable::stage_private(path, bytes)?,
            _guard: guard,
        })
    }
    pub(in crate::meeting::speakers::voices) fn commit(self) -> Result<Durability> {
        self.commit_with(crate::durable::sync_directory)
    }
    pub(in crate::meeting::speakers::voices) fn commit_with(
        self,
        mut sync: impl FnMut(&Path) -> io::Result<()>,
    ) -> Result<Durability> {
        let parent = self.staged.install()?;
        Ok(if sync(&parent).or_else(|_| sync(&parent)).is_ok() {
            Durability::Synced
        } else {
            Durability::Uncertain
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("voice-files-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        dir
    }
    #[test]
    fn recovery_and_erase_cover_interrupted_first_write_and_replacement() {
        let dir = fixture();
        let file = dir.join("voices-v1.enc");
        let other = dir.join("voices-v1.enc.1.notes.tmp");
        fs::write(&other, b"unrelated").unwrap();
        let abandon = || {
            let stage = crate::durable::stage_private(&file, b"encrypted").unwrap();
            std::mem::forget(stage);
            assert_eq!(stages(&file).unwrap().len(), 1);
        };
        abandon();
        recover(&file).unwrap();
        assert!(stages(&file).unwrap().is_empty() && !file.exists());
        abandon();
        clean(&file, true).unwrap();
        assert!(stages(&file).unwrap().is_empty());
        fs::write(&file, b"original").unwrap();
        abandon();
        recover(&file).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"original");
        abandon();
        clean(&file, true).unwrap();
        assert!(stages(&file).unwrap().is_empty() && !file.exists());
        assert_eq!(fs::read(&other).unwrap(), b"unrelated");
        clean(&file, true).unwrap();
        fs::create_dir(dir.join("voices-v1.enc.2.3.tmp")).unwrap();
        assert!(clean(&file, true).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn erase_distinguishes_missing_from_inaccessible() {
        let dir = fixture();
        let path = dir.join("voices-v1.enc");
        clean(&path, true).unwrap();
        fs::write(&path, "fixture").unwrap();
        assert!(clean(&path.join("child"), true).is_err());
        clean(&path, true).unwrap();
        assert!(!path.try_exists().unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn erase_waits_for_live_stage() {
        let dir = fixture();
        let file = dir.join("voices-v1.enc");
        let prepared = Prepared::stage(&file, b"new", None).unwrap();
        let contender = File::open(file.with_extension("enc.lock")).unwrap();
        assert!(fs2::FileExt::try_lock_exclusive(&contender).is_err());
        drop(contender);
        std::thread::scope(|scope| {
            let erase = scope.spawn(|| clean(&file, true));
            prepared.commit().unwrap();
            erase.join().unwrap().unwrap();
        });
        assert!(!file.exists() && stages(&file).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn transient_directory_sync_failure_is_retried() {
        let dir = fixture();
        let file = dir.join("voices-v1.enc");
        let mut attempts = 0;
        let outcome = Prepared::stage(&file, b"replacement", None)
            .unwrap()
            .commit_with(|_| {
                attempts += 1;
                if attempts == 1 {
                    Err(io::Error::other("temporary"))
                } else {
                    Ok(())
                }
            })
            .unwrap();
        assert_eq!(outcome, Durability::Synced);
        assert_eq!(attempts, 2);
        fs::remove_dir_all(dir).unwrap();
    }
}
