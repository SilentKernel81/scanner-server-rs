//! One server per data folder: two servers on the same `data/` would both process the capture
//! queue, both write the same databases and both publish picture indexes over each other.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::Path;

pub const LOCK_NAME: &str = "server.lock";

/// Held for as long as the server (or an offline restore) works on a data folder: dropping it
/// lets the next one in. The lock is the operating system's (`flock`), so it goes away with the
/// process however that ends - a stale file never keeps a server from starting.
#[derive(Debug)]
pub struct InstanceLock {
    file: File,
}

/// Take `data_dir/server.lock`, or say who holds it.
pub fn lock_data_dir(data_dir: &Path) -> Result<InstanceLock, String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("cannot create {}: {e}", data_dir.display()))?;
    let path = data_dir.join(LOCK_NAME);
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let holder = text.lines().next().unwrap_or("").trim();
            let who = if holder.is_empty() {
                String::new()
            } else {
                format!(" (process {holder})")
            };
            return Err(format!(
                "Another card-server is already using the data folder {}{who}. \
                 Stop it first, or start this one with a different --data-dir.",
                data_dir.display()
            ));
        }
        Err(TryLockError::Error(e)) => {
            return Err(format!("cannot lock {}: {e}", path.display()));
        }
    }
    let _ = file.set_len(0);
    let _ = writeln!(file, "{}", std::process::id());
    let _ = file.flush();
    Ok(InstanceLock { file })
}

impl InstanceLock {
    /// Note the address the server answers on (the lock file's second line), for a second start
    /// of the desktop program to open and for `--quit`.
    pub fn record_url(&mut self, url: &str) {
        use std::io::Seek;
        let _ = self.file.set_len(0);
        let _ = self.file.seek(std::io::SeekFrom::Start(0));
        let _ = write!(self.file, "{}\n{url}\n", std::process::id());
        let _ = self.file.flush();
    }
}

/// Who holds a data folder's lock, as its file says: the process id and, once it listens, its
/// address. `None` when nobody holds it (the file may still be there: the lock is the
/// operating system's).
pub fn holder(data_dir: &Path) -> Option<(i32, Option<String>)> {
    let path = data_dir.join(LOCK_NAME);
    let file = OpenOptions::new().read(true).write(true).open(&path).ok()?;
    if file.try_lock().is_ok() {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let mut lines = text.lines();
    let pid = lines.next()?.trim().parse().ok()?;
    let url = lines.next().map(str::trim).filter(|u| !u.is_empty()).map(str::to_string);
    Some((pid, url))
}
