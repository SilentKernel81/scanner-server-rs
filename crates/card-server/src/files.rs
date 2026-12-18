//! File helpers shared by the backups: photos linked rather than copied, zips written from
//! files on disk, and zips from outside read with every size checked before anything unpacks.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};

/// A capture photo's name: plain, no folder, a picture's extension (`<id>.jpg`, `<id>_foil.jpg`).
pub fn is_photo_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= 128
        && stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && matches!(ext, "jpg" | "jpeg" | "png" | "webp")
}

/// The photos directly in `dir` (its subfolders - the stations' debug frames - are not photos).
pub fn photos_in(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if is_photo_name(&name) && entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            found.push((name, entry.path()));
        }
    }
    found.sort();
    found
}

/// `target` made to hold what `source` holds: a hard link (no extra space; it stays when the
/// app deletes its own copy), or a copy where links don't work. An existing `target` is kept.
pub fn link_or_copy(source: &Path, target: &Path) -> io::Result<bool> {
    if target.exists() {
        return Ok(false);
    }
    match fs::hard_link(source, target) {
        Ok(()) => Ok(true),
        Err(_) => fs::copy(source, target).map(|_| true),
    }
}

/// A file or folder removed when this goes out of scope (a temporary that must not stay
/// behind when something fails half way).
pub struct RemoveOnDrop(pub PathBuf);

impl RemoveOnDrop {
    /// Keep the path after all (it was moved into place).
    pub fn disarm(mut self) {
        self.0 = PathBuf::new();
    }
}

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if self.0.as_os_str().is_empty() {
            return;
        }
        if self.0.is_dir() {
            let _ = fs::remove_dir_all(&self.0);
        } else {
            let _ = fs::remove_file(&self.0);
        }
    }
}

/// A zip being written from files on disk.
pub struct ZipOut {
    zip: zip::ZipWriter<BufWriter<File>>,
}

impl ZipOut {
    pub fn create(path: &Path) -> io::Result<Self> {
        Ok(Self {
            zip: zip::ZipWriter::new(BufWriter::new(File::create(path)?)),
        })
    }

    fn options(compress: bool) -> zip::write::SimpleFileOptions {
        let method = if compress {
            zip::CompressionMethod::Deflated
        } else {
            zip::CompressionMethod::Stored
        };
        // Large files (a big catalog, a big collection) need the 64-bit headers
        zip::write::SimpleFileOptions::default()
            .compression_method(method)
            .large_file(true)
    }

    /// Add a file from disk. `compress`: databases and text shrink; pictures and zips don't.
    pub fn file(&mut self, name: &str, path: &Path, compress: bool) -> io::Result<()> {
        self.zip
            .start_file(name, Self::options(compress))
            .map_err(io::Error::other)?;
        let mut src = BufReader::new(File::open(path)?);
        io::copy(&mut src, &mut self.zip)?;
        Ok(())
    }

    pub fn bytes(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        self.zip
            .start_file(name, Self::options(true))
            .map_err(io::Error::other)?;
        self.zip.write_all(data)
    }

    pub fn finish(self) -> io::Result<()> {
        let mut out = self.zip.finish().map_err(io::Error::other)?;
        out.flush()?;
        out.get_ref().sync_all()
    }
}

/// An uploaded zip, opened: the size of every file in it from the zip's own directory, read
/// before anything is unpacked (a small file must not unpack to fill the disk).
pub struct ZipIn<R: Read + Seek> {
    pub zip: zip::ZipArchive<R>,
    pub sizes: HashMap<String, u64>,
}

impl<R: Read + Seek> ZipIn<R> {
    /// `None` when it is not a zip, is damaged, or names a file twice.
    pub fn open(input: R) -> Option<Self> {
        let mut zip = zip::ZipArchive::new(input).ok()?;
        let mut sizes = HashMap::new();
        for i in 0..zip.len() {
            let f = zip.by_index_raw(i).ok()?;
            if f.is_dir() {
                continue;
            }
            let name = f.name().ok()?.to_string();
            if sizes.insert(name, f.size()).is_some() {
                return None;
            }
        }
        Some(Self { zip, sizes })
    }

    pub fn total(&self) -> u64 {
        self.sizes.values().sum()
    }

    /// Unpack `name` into `dest`: exactly the size the directory gave, or an error (a zip
    /// whose entries say less than they hold stops at what they said).
    pub fn extract(&mut self, name: &str, dest: &Path) -> io::Result<()> {
        let size = *self
            .sizes
            .get(name)
            .ok_or_else(|| io::Error::other(format!("{name} missing")))?;
        let entry = self.zip.by_name(name).map_err(io::Error::other)?;
        let mut out = BufWriter::new(File::create(dest)?);
        let copied = io::copy(&mut entry.take(size + 1), &mut out)?;
        if copied != size {
            return Err(io::Error::other(format!("{name} is damaged")));
        }
        out.flush()?;
        Ok(())
    }

    /// A small file read whole (`max` bytes at most).
    pub fn read_small(&mut self, name: &str, max: u64) -> io::Result<Vec<u8>> {
        let size = *self
            .sizes
            .get(name)
            .ok_or_else(|| io::Error::other(format!("{name} missing")))?;
        if size > max {
            return Err(io::Error::other(format!("{name} is too big")));
        }
        let mut buf = Vec::new();
        self.zip
            .by_name(name)
            .map_err(io::Error::other)?
            .take(max)
            .read_to_end(&mut buf)?;
        Ok(buf)
    }
}

/// The SQLite database at `path`, checked: it opens, it is whole (`quick_check`), and it has
/// `table`. Read-only: a file from outside is not changed by looking at it.
pub fn check_sqlite(path: &Path, table: &str) -> Result<(), String> {
    use rusqlite::{Connection, OpenFlags};
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "not a database".to_string())?;
    let ok: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(|_| "not a database, or damaged".to_string())?;
    if ok != "ok" {
        return Err("damaged".into());
    }
    let has: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get(0),
        )
        .map_err(|_| "not a database".to_string())?;
    if has == 0 {
        return Err(format!("it has no {table} table"));
    }
    Ok(())
}

/// A consistent copy of a live SQLite database (`VACUUM INTO`): what is in its WAL included,
/// never a half-written page - a plain file copy of a database in WAL mode can be missing
/// everything written since its last checkpoint.
pub fn snapshot_sqlite(live: &Path, target: &Path) -> Result<(), String> {
    let conn = rusqlite::Connection::open(live).map_err(|e| e.to_string())?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(10));
    conn.execute("VACUUM INTO ?1", [target.to_string_lossy()])
        .map_err(|e| format!("snapshot of {}: {e}", live.display()))?;
    Ok(())
}
