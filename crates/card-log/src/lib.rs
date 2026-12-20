//! Log files for the server and the station: what is printed also goes to size-capped files in
//! a log folder (`app.log` everything from INFO, `errors.log` warnings and errors, or one file
//! per program), each kept to a few MB with its older part beside it (`app.log.1`, ...), and a
//! panic is written to `crash-<program>.log` before the process goes.
//!
//! The file names are fixed: the support bundle tails them by name.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::level_filters::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

/// Which build this is: the commit (and its date, "+changes" when the working tree differed),
/// what `CARD_BUILD` said at build time, or "unknown build" (see build.rs).
pub const BUILD: &str = env!("CARD_BUILD");

/// How big a log file grows before it is moved aside, and how many moved-aside parts are kept.
pub const MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const KEEP: usize = 2;

struct Inner {
    path: PathBuf,
    file: Option<File>,
    size: u64,
    max: u64,
    keep: usize,
}

impl Inner {
    fn open(&mut self) -> io::Result<()> {
        let file = OpenOptions::new().create(true).append(true).open(&self.path)?;
        self.size = file.metadata().map(|m| m.len()).unwrap_or(0);
        self.file = Some(file);
        Ok(())
    }

    /// `app.log` -> `app.log.1` -> `app.log.2`; the oldest part goes.
    fn rotate(&mut self) -> io::Result<()> {
        self.file = None;
        let part = |n: usize| PathBuf::from(format!("{}.{n}", self.path.display()));
        let _ = fs::remove_file(part(self.keep));
        for n in (1..self.keep).rev() {
            let _ = fs::rename(part(n), part(n + 1));
        }
        if self.keep > 0 {
            let _ = fs::rename(&self.path, part(1));
        } else {
            let _ = fs::remove_file(&self.path);
        }
        self.open()
    }
}

/// A log file kept under `max` bytes (whole lines: a line is never split between two parts).
#[derive(Clone)]
pub struct LogFile(Arc<Mutex<Inner>>);

impl LogFile {
    pub fn open(path: &Path, max: u64, keep: usize) -> io::Result<Self> {
        let mut inner = Inner { path: path.to_path_buf(), file: None, size: 0, max, keep };
        inner.open()?;
        Ok(LogFile(Arc::new(Mutex::new(inner))))
    }
}

impl Write for LogFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut inner = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if inner.size > 0 && inner.size + buf.len() as u64 > inner.max {
            inner.rotate()?;
        }
        if inner.file.is_none() {
            inner.open()?;
        }
        let file = inner.file.as_mut().expect("opened above");
        file.write_all(buf)?;
        inner.size += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut inner = self.0.lock().unwrap_or_else(|p| p.into_inner());
        match inner.file.as_mut() {
            Some(f) => f.flush(),
            None => Ok(()),
        }
    }
}

/// The level printed and written by default (`RUST_LOG` changes what is printed).
fn env_filter() -> EnvFilter {
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"))
}

/// Print only (a command that runs once, a test).
pub fn init_stdout() {
    let _ = tracing_subscriber::fmt().with_env_filter(env_filter()).try_init();
}

/// Print, and write `files` (name, lowest level) in `dir`; a panic goes to
/// `dir/crash-<program>.log`. A folder that can't be written is said on stderr and the program
/// goes on printing only. Returns the folder written to, if any.
pub fn init(dir: &Path, program: &str, files: &[(&str, LevelFilter)]) -> Option<PathBuf> {
    let stdout = tracing_subscriber::fmt::layer().with_filter(env_filter());
    let mut layers: Vec<Box<dyn Layer<tracing_subscriber::Registry> + Send + Sync>> = vec![Box::new(stdout)];
    let mut written = None;
    match fs::create_dir_all(dir) {
        Ok(()) => {
            for (name, level) in files {
                match LogFile::open(&dir.join(name), MAX_BYTES, KEEP) {
                    Ok(file) => {
                        let layer = tracing_subscriber::fmt::layer()
                            .with_ansi(false)
                            .with_writer(move || file.clone())
                            .with_filter(*level);
                        layers.push(Box::new(layer));
                        written = Some(dir.to_path_buf());
                    }
                    Err(e) => eprintln!("Log file {} can't be written: {e}", dir.join(name).display()),
                }
            }
            install_crash_log(dir.join(format!("crash-{program}.log")));
        }
        Err(e) => eprintln!("Log folder {} can't be made: {e}", dir.display()),
    }
    let _ = tracing_subscriber::registry().with(layers).try_init();
    tracing::info!("{program} {} starting, build {BUILD}", env!("CARGO_PKG_VERSION"));
    written
}

thread_local! {
    static EXPECTED_PANIC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f`, catching a panic it is known to raise (a library's on input it does not know): that
/// one is no crash - not written to the crash log nor printed; `Err` when it panicked.
pub fn catch_expected_panic<R>(f: impl FnOnce() -> R) -> std::thread::Result<R> {
    EXPECTED_PANIC.with(|e| e.set(true));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    EXPECTED_PANIC.with(|e| e.set(false));
    r
}

/// From now on a panic is also written to `path` (appended: the earlier crashes stay), then
/// handled as before (printed, the thread or process ends).
pub fn install_crash_log(path: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if EXPECTED_PANIC.with(|e| e.get()) {
            return;
        }
        let thread = std::thread::current();
        let report = crash_report(thread.name().unwrap_or("unnamed"), &info.to_string(), &std::backtrace::Backtrace::force_capture().to_string());
        let _ = write_crash(&path, &report);
        previous(info);
    }));
}

/// The text one panic leaves in the crash log.
pub fn crash_report(thread: &str, panic: &str, backtrace: &str) -> String {
    format!(
        "==== {} (version {}, {}) ====\nthread '{thread}' {panic}\n{backtrace}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f %z"),
        env!("CARGO_PKG_VERSION"),
        BUILD,
    )
}

/// Append a report to the crash log, synchronously (the process may be about to end).
pub fn write_crash(path: &Path, report: &str) -> io::Result<()> {
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(report.as_bytes())?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("card-log-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_log_file_is_kept_small_with_its_older_parts() {
        let d = dir();
        let path = d.join("app.log");
        let mut log = LogFile::open(&path, 100, 2).unwrap();
        for i in 0..20 {
            log.write_all(format!("line {i:02} ........................\n").as_bytes()).unwrap();
        }
        let size = |p: &Path| fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        assert!(size(&path) <= 100, "{}", size(&path));
        assert!(size(&d.join("app.log.1")) <= 100);
        assert!(d.join("app.log.2").is_file());
        assert!(!d.join("app.log.3").exists(), "only two older parts");
        let newest = fs::read_to_string(&path).unwrap();
        assert!(newest.ends_with("line 19 ........................\n"), "{newest}");
        assert!(newest.lines().all(|l| l.starts_with("line ")), "whole lines only");
        // Reopened (the program started again): it goes on from the size on disk
        let before = size(&path);
        let mut again = LogFile::open(&path, 100, 2).unwrap();
        again.write_all(b"x\n").unwrap();
        assert!(size(&path) == before + 2 || size(&path) == 2);
        fs::remove_dir_all(&d).unwrap();
    }

    /// The hook itself, in a child process (a hook set here would catch every test's panic):
    /// the child installs it and panics, the crash log names where.
    #[test]
    fn a_panic_is_written_to_the_crash_log() {
        if let Ok(path) = std::env::var("CARD_LOG_CRASH_CHILD") {
            install_crash_log(PathBuf::from(path));
            // A panic caught on purpose is no crash: not in the log
            assert!(catch_expected_panic(|| panic!("an expected panic")).is_err());
            assert_eq!(catch_expected_panic(|| 7).unwrap(), 7);
            panic!("planted panic for the crash log");
        }
        let d = dir();
        let path = d.join("crash-test.log");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::a_panic_is_written_to_the_crash_log", "--nocapture"])
            .env("CARD_LOG_CRASH_CHILD", &path)
            .output()
            .unwrap();
        assert!(!out.status.success(), "the child panicked");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("planted panic for the crash log"), "{text}");
        assert!(text.contains("src/lib.rs"), "where it happened: {text}");
        assert!(!text.contains("an expected panic"), "a caught one is not a crash: {text}");
        assert_eq!(text.matches("==== ").count(), 1);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_crash_is_appended_with_its_place() {
        let d = dir();
        let path = d.join("crash-server.log");
        write_crash(&path, &crash_report("main", "panicked at src/x.rs:1:2:\nboom", "0: frame")).unwrap();
        write_crash(&path, &crash_report("worker", "panicked at src/y.rs:3:4:\nagain", "")).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("thread 'main' panicked at src/x.rs:1:2:\nboom"));
        assert!(text.contains("0: frame"));
        assert!(text.contains("thread 'worker'"), "the earlier crash stays");
        assert_eq!(text.matches("==== ").count(), 2);
        fs::remove_dir_all(&d).unwrap();
    }
}
