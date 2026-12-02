use anyhow::{anyhow, ensure, Context, Result};
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc, Mutex, MutexGuard};
use tokio::sync::{Notify, RwLock};
use uuid::Uuid;

pub struct Profile {
    pub(crate) id: Uuid,
    pub db: Mutex<Connection>,
    pub dir: PathBuf,
    pub root: PathBuf,
    pub operations: Arc<RwLock<()>>,
    pub restoring: AtomicBool,
    pub backup_changed: Notify,
    selected: Mutex<HashSet<PathBuf>>,
    owner: Mutex<Option<File>>,
}

impl Profile {
    pub fn open(root: PathBuf) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)?;
        let owner = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("owner.lock"))?;
        owner
            .try_lock()
            .context("Another Takt process owns this profile")?;
        let pointer = root.join("current");
        let id = match fs::read_to_string(&pointer) {
            Ok(id) => Uuid::parse_str(id.trim()).context("Damaged Takt profile selector")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Uuid::new_v4(),
            Err(e) => return Err(e.into()),
        };
        let dir = root.join("profiles").join(id.to_string());
        if pointer.exists() {
            ensure!(
                dir.join("takt.db").is_file(),
                "Selected Takt profile database is missing"
            );
        }
        fs::create_dir_all(dir.join("attachments"))?;
        let mut db = Connection::open(dir.join("takt.db"))?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        crate::domain::initialize(&mut db).map_err(anyhow::Error::msg)?;
        crate::chat::initialize(&mut db).map_err(anyhow::Error::msg)?;
        if !pointer.exists() {
            select(&root, id)?;
        }
        Ok(Self {
            id,
            db: Mutex::new(db),
            dir,
            root,
            operations: Arc::default(),
            restoring: false.into(),
            backup_changed: Notify::new(),
            selected: Mutex::default(),
            owner: Mutex::new(Some(owner)),
        })
    }
    pub(crate) fn release_for_restart(&self) {
        // LaunchServices starts the successor before the old process has exited.
        // The router has committed the new selector and closed this profile to further commands.
        drop(self.owner.lock().unwrap().take());
    }

    pub fn connection(&self) -> Result<MutexGuard<'_, Connection>> {
        self.db
            .lock()
            .map_err(|_| anyhow!("Profile database is unavailable"))
    }
    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .connection()?
            .query_row("SELECT value FROM settings WHERE key=?", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }
    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        put(&*self.connection()?, key, value)
    }
    pub fn remember_path(&self, path: &Path) -> Result<()> {
        self.selected
            .lock()
            .map_err(|_| anyhow!("File selection unavailable"))?
            .insert(path.canonicalize()?);
        Ok(())
    }
    pub fn picked(&self, path: &Path) -> Result<bool> {
        Ok(self
            .selected
            .lock()
            .map_err(|_| anyhow!("File selection unavailable"))?
            .contains(&path.canonicalize()?))
    }
}

pub fn put(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute("INSERT INTO settings(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[key,value])?;
    Ok(())
}

pub fn select(root: &Path, id: Uuid) -> Result<()> {
    // All profile files stay together. The durable rename is the restore commit point.
    let mut next = tempfile::NamedTempFile::new_in(root)?;
    writeln!(next, "{id}")?;
    next.as_file().sync_all()?;
    next.persist(root.join("current"))?;
    File::open(root)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn successor_can_open_after_handoff() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let old = Profile::open(root.clone()).unwrap();
        assert!(Profile::open(root.clone()).is_err());
        old.release_for_restart();
        let successor = Profile::open(root).unwrap();
        assert_eq!(successor.id, old.id);
    }
}
