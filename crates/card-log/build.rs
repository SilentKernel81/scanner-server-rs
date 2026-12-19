//! Which build this is, for every start's log line and the support file: the commit, "+changes"
//! when the working tree differed from it, or what `CARD_BUILD` says (a Docker build or the
//! AppImage script passes it, as they build without `.git`); "unknown build" otherwise.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    println!("cargo:rerun-if-env-changed=CARD_BUILD");
    let top = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for f in [".git/HEAD", ".git/index", ".git/refs/heads", ".git/packed-refs"] {
        let p = top.join(f);
        if p.exists() {
            println!("cargo:rerun-if-changed={}", p.display());
        }
    }
    let build = match std::env::var("CARD_BUILD").ok().filter(|b| !b.trim().is_empty()) {
        Some(b) => b.trim().to_string(),
        None => match git(&["rev-parse", "--short=12", "HEAD"]) {
            Some(commit) => {
                let changed = git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
                let date = git(&["log", "-1", "--format=%cs"]).unwrap_or_default();
                format!("{commit}{} ({date})", if changed { "+changes" } else { "" })
            }
            None => "unknown build".into(),
        },
    };
    println!("cargo:rustc-env=CARD_BUILD={build}");
}
