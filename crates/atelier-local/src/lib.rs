//! Work the desktop host does on the person's own machine, kept out of `app/` so it builds and tests without a
//! webview. `app/src/sync.rs` exposes it as Tauri commands.
//!
//! "Sync to this computer": a session on a remote server, unpacked into a git worktree of the person's own clone,
//! so they can build and run it here without committing or pushing anything.
//!
//! The server sends a bundle (`session.export`) holding a snapshot commit: its tree is the session's worktree as
//! it is (uncommitted and untracked files too), its parent the worktree's HEAD. Here that becomes a detached
//! worktree whose HEAD is the session's HEAD and whose files are the snapshot, so `git status` shows what the
//! session has uncommitted, as it does on the server. Ignored files (`target/`, `node_modules/`) are never
//! touched, so builds stay warm across syncs.
//!
//! What was last synced is kept in refs (`refs/atelier/synced/<name>/{head,snapshot}`); a sync that would
//! overwrite changes made here since is refused unless forced.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

/// Refs offered to the server as already here: enough to cover any branch a session starts from.
const HAVES: usize = 256;
/// Gitignored directories cloned (copy-on-write) from the clone into a new worktree, as the server does.
const SEED_DIRS: &[&str] = &["target", "node_modules", ".venv"];

#[derive(Serialize)]
pub struct LocalRepo {
    /// The clone's top-level directory, `~` expanded.
    pub repo: String,
    /// Its newest ref tips, newest first.
    pub haves: Vec<String>,
}

#[derive(Serialize, Debug)]
pub struct Synced {
    /// The worktree on this machine.
    pub path: String,
    /// It was made by this sync.
    pub created: bool,
}

/// Checks that `repo` is a git clone here, and lists what it has for the server to leave out of the bundle.
pub fn local_repo(repo: &str) -> Result<LocalRepo, String> {
    let dir = expand(repo);
    let top = git(&dir, &["rev-parse", "--show-toplevel"])
        .map_err(|_| format!("{} isn't a git repository", dir.display()))?;
    let count = format!("--count={HAVES}");
    let refs = git(
        Path::new(&top),
        &[
            "for-each-ref",
            "--sort=-committerdate",
            &count,
            "--format=%(objectname)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?;
    let mut haves: Vec<String> = Vec::new();
    for r in refs.lines() {
        if !haves.iter().any(|h| h == r) {
            haves.push(r.to_owned());
        }
    }
    Ok(LocalRepo { repo: top, haves })
}

/// Where `name`'s worktree of `repo` lives: `<home>/synced/<repo name>/<name>`.
pub fn destination(home: &Path, repo: &Path, name: &str) -> PathBuf {
    let repo_name = repo.file_name().and_then(|n| n.to_str()).unwrap_or("repo");
    home.join("synced").join(safe(repo_name)).join(safe(name))
}

/// Unpacks a `session.export` into [`destination`]. Refuses with `CHANGED_HERE` and the changed paths, one per
/// line, when that would overwrite work done here; `force` overwrites it.
pub struct Export<'a> {
    pub repo: &'a Path,
    pub dest: &'a Path,
    pub name: &'a str,
    pub bundle: &'a [u8],
    pub bundle_ref: &'a str,
    pub head: &'a str,
    pub snapshot: &'a str,
}

pub fn apply(x: &Export, force: bool) -> Result<Synced, String> {
    let name = safe(x.name);
    for c in [x.head, x.snapshot] {
        if c.is_empty() || !c.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("not a commit id: {c:?}"));
        }
    }
    if !x.bundle.is_empty() {
        if !x.bundle_ref.starts_with("refs/atelier/") {
            return Err(format!("unexpected ref in bundle: {}", x.bundle_ref));
        }
        let file = temp("bundle");
        std::fs::write(&file, x.bundle).map_err(|e| e.to_string())?;
        let fetched = git(x.repo, &["fetch", "-q", "--no-write-fetch-head", &file.to_string_lossy(), x.bundle_ref]);
        let _ = std::fs::remove_file(&file);
        fetched.map_err(|e| {
            if e.contains("prerequisite") || e.contains("Repository lacks") {
                format!("{e}\nThis clone is missing commits the session builds on; fetch or pull it, then sync again.")
            } else {
                e
            }
        })?;
    }
    if git(x.repo, &["cat-file", "-e", &format!("{}^{{commit}}", x.snapshot)]).is_err() {
        return Err("the snapshot didn't arrive in this clone".into());
    }
    let head_ref = format!("refs/atelier/synced/{name}/head");
    let snap_ref = format!("refs/atelier/synced/{name}/snapshot");
    let created = !x.dest.join(".git").exists();
    if created {
        if x.dest.exists() && std::fs::read_dir(x.dest).map_err(|e| e.to_string())?.next().is_some() {
            return Err(format!("{} exists and isn't a git worktree; move it away first", x.dest.display()));
        }
        // A worktree left registered after its directory was deleted would block `worktree add`.
        let _ = git(x.repo, &["worktree", "prune"]);
        std::fs::create_dir_all(x.dest.parent().ok_or("bad destination")?).map_err(|e| e.to_string())?;
        git(x.repo, &["worktree", "add", "-q", "--detach", &x.dest.to_string_lossy(), x.head])?;
        seed(x.repo, x.dest);
    } else {
        let edited = local_edits(x.dest, &head_ref, &snap_ref)?;
        if !edited.is_empty() && !force {
            return Err(format!("CHANGED_HERE\n{}", edited.join("\n")));
        }
        // Make the last snapshot's files tracked, so the hard reset below also removes the ones the new one lacks.
        if let Ok(old) = git(x.dest, &["rev-parse", "--verify", "-q", &format!("{snap_ref}^{{commit}}")]) {
            git(x.dest, &["reset", "-q", &old])?;
        }
    }
    git(x.dest, &["reset", "-q", "--hard", x.snapshot])?;
    git(x.dest, &["reset", "-q", x.head])?;
    git(x.repo, &["update-ref", &head_ref, x.head])?;
    git(x.repo, &["update-ref", &snap_ref, x.snapshot])?;
    Ok(Synced { path: x.dest.to_string_lossy().into_owned(), created })
}

/// Files that differ here from what was last synced (a commit made here counts too). Everything, if there's no
/// record of a last sync.
fn local_edits(dest: &Path, head_ref: &str, snap_ref: &str) -> Result<Vec<String>, String> {
    let (Ok(head), Ok(snap)) = (
        git(dest, &["rev-parse", "--verify", "-q", &format!("{head_ref}^{{commit}}")]),
        git(dest, &["rev-parse", "--verify", "-q", &format!("{snap_ref}^{{tree}}")]),
    ) else {
        return Ok(vec![format!("(no record of the last sync into {})", dest.display())]);
    };
    let mut edited = Vec::new();
    if git(dest, &["rev-parse", "HEAD"])? != head {
        edited.push("(commits made here)".to_owned());
    }
    // The tree as it stands, staged through a throwaway index so the worktree's own is untouched.
    let index = temp("index");
    let index_s = index.to_string_lossy().into_owned();
    let tree = git_env(dest, &[("GIT_INDEX_FILE", &index_s)], &["read-tree", "HEAD"])
        .and_then(|_| git_env(dest, &[("GIT_INDEX_FILE", &index_s)], &["add", "-A"]))
        .and_then(|_| git_env(dest, &[("GIT_INDEX_FILE", &index_s)], &["write-tree"]));
    let _ = std::fs::remove_file(&index);
    let tree = tree?;
    if tree != snap {
        edited.extend(git(dest, &["diff-tree", "-r", "--name-only", &snap, &tree])?.lines().map(str::to_owned));
    }
    Ok(edited)
}

/// Best effort, like the server's: without copy-on-write a full copy would cost more than it saves.
fn seed(repo: &Path, dest: &Path) {
    let Ok(ignored) = git(repo, &["ls-files", "--others", "--ignored", "--exclude-standard", "--directory"]) else {
        return;
    };
    for rel in ignored.lines().map(|l| l.trim_end_matches('/')) {
        let rel = Path::new(rel);
        if !rel.file_name().is_some_and(|n| SEED_DIRS.iter().any(|d| n == *d)) {
            continue;
        }
        let (src, dst) = (repo.join(rel), dest.join(rel));
        let Some(parent) = dst.parent() else { continue };
        if !src.is_dir() || dst.exists() || !parent.is_dir() {
            continue;
        }
        let cow = if cfg!(target_os = "macos") { "-c" } else { "--reflink=always" };
        if !Command::new("cp").args(["-R", cow]).arg(&src).arg(parent).status().is_ok_and(|s| s.success()) {
            let _ = std::fs::remove_dir_all(&dst);
        }
    }
}

/// A temporary path no other sync (in this process or another) uses at the same time.
fn temp(ext: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("atelier-sync-{}-{n}.{ext}", std::process::id()))
}

fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/").or(if p == "~" { Some("") } else { None }) {
        Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(p),
    }
}

/// A single path component made of `[A-Za-z0-9._-]`.
fn safe(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '-' }).collect();
    let t = t.trim_matches('.').to_owned();
    if t.is_empty() { "session".into() } else { t }
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_env(dir, &[], args)
}

fn git_env(dir: &Path, env: &[(&str, &str)], args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(["-c", "core.quotepath=false", "-C"])
        .arg(dir)
        .args(args)
        .envs(env.iter().copied())
        // A GUI app has no terminal to prompt on.
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("couldn't run git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) -> String {
        git_env(
            dir,
            &[
                ("GIT_AUTHOR_NAME", "t"),
                ("GIT_AUTHOR_EMAIL", "t@t"),
                ("GIT_COMMITTER_NAME", "t"),
                ("GIT_COMMITTER_EMAIL", "t@t"),
            ],
            args,
        )
        .unwrap()
    }

    /// A "server" worktree's state as `session.export` would send it: (head, snapshot, bundle).
    fn export(server: &Path, haves: &[&str]) -> (String, String, Vec<u8>) {
        let head = sh(server, &["rev-parse", "HEAD"]);
        sh(server, &["add", "-A"]);
        let tree = sh(server, &["write-tree"]);
        let snap = sh(server, &["commit-tree", &tree, "-p", &head, "-m", "snap"]);
        sh(server, &["reset", "-q"]);
        sh(server, &["update-ref", "refs/atelier/exporting/x", &snap]);
        let file = server.join("../b.bundle");
        let f = file.to_string_lossy().into_owned();
        let mut args = vec!["bundle", "create", "-q", &f, "refs/atelier/exporting/x", "--not"];
        args.extend(haves);
        sh(server, &args);
        (head, snap, std::fs::read(&file).unwrap())
    }

    fn sync(
        local: &Path,
        dest: &Path,
        (head, snap, bundle): &(String, String, Vec<u8>),
        force: bool,
    ) -> Result<Synced, String> {
        let x = Export {
            repo: local,
            dest,
            name: "s1",
            bundle,
            bundle_ref: "refs/atelier/exporting/x",
            head,
            snapshot: snap,
        };
        apply(&x, force)
    }

    #[test]
    fn syncs_uncommitted_work_and_guards_local_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let (server, local, dest) = (tmp.path().join("server"), tmp.path().join("local"), tmp.path().join("synced/s1"));
        std::fs::create_dir_all(&server).unwrap();
        sh(&server, &["init", "-q"]);
        std::fs::write(server.join("a.txt"), "a\n").unwrap();
        std::fs::write(server.join("gone.txt"), "x\n").unwrap();
        std::fs::write(server.join(".gitignore"), "target/\n").unwrap();
        sh(&server, &["add", "."]);
        sh(&server, &["commit", "-qm", "base"]);
        let base = sh(&server, &["rev-parse", "HEAD"]);
        sh(tmp.path(), &["clone", "-q", &server.to_string_lossy(), &local.to_string_lossy()]);

        // The session commits once and leaves more uncommitted: a modified file, a new one, a deleted one.
        std::fs::write(server.join("a.txt"), "a2\n").unwrap();
        sh(&server, &["commit", "-qam", "work"]);
        std::fs::write(server.join("a.txt"), "a3\n").unwrap();
        std::fs::write(server.join("new.txt"), "n\n").unwrap();
        std::fs::remove_file(server.join("gone.txt")).unwrap();
        let first = export(&server, &[&base]);
        let r = sync(&local, &dest, &first, false).unwrap();
        assert!(r.created);
        assert_eq!(std::fs::read_to_string(dest.join("a.txt")).unwrap(), "a3\n");
        assert!(dest.join("new.txt").exists() && !dest.join("gone.txt").exists());
        assert_eq!(sh(&dest, &["rev-parse", "HEAD"]), first.0);
        assert_eq!(sh(&dest, &["status", "--porcelain"]), "M a.txt\n D gone.txt\n?? new.txt"); // first line's space trimmed
        // The person's own checkout is untouched.
        assert_eq!(std::fs::read_to_string(local.join("a.txt")).unwrap(), "a\n");

        // Next round: new.txt goes away on the server; a build artefact here (ignored) must survive.
        std::fs::create_dir_all(dest.join("target")).unwrap();
        std::fs::write(dest.join("target/out"), "built").unwrap();
        std::fs::remove_file(server.join("new.txt")).unwrap();
        std::fs::write(server.join("b.txt"), "b\n").unwrap();
        let second = export(&server, &[&base]);
        let r = sync(&local, &dest, &second, false).unwrap();
        assert!(!r.created);
        assert!(!dest.join("new.txt").exists() && dest.join("b.txt").exists());
        assert!(dest.join("target/out").exists());

        // An edit made here is not silently overwritten.
        std::fs::write(dest.join("a.txt"), "mine\n").unwrap();
        std::fs::write(server.join("b.txt"), "b2\n").unwrap();
        let third = export(&server, &[&second.1]);
        let e = sync(&local, &dest, &third, false).unwrap_err();
        assert_eq!(e, "CHANGED_HERE\na.txt");
        sync(&local, &dest, &third, true).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("a.txt")).unwrap(), "a3\n");
        assert_eq!(std::fs::read_to_string(dest.join("b.txt")).unwrap(), "b2\n");

        // Nothing new: an empty bundle still syncs, from what's already here.
        let again = (third.0.clone(), third.1.clone(), Vec::new());
        sync(&local, &dest, &again, false).unwrap();
    }

    #[test]
    fn missing_history_says_to_fetch() {
        let tmp = tempfile::tempdir().unwrap();
        let (server, local) = (tmp.path().join("server"), tmp.path().join("local"));
        std::fs::create_dir_all(&server).unwrap();
        sh(&server, &["init", "-q"]);
        sh(&server, &["commit", "-q", "--allow-empty", "-m", "one"]);
        sh(tmp.path(), &["clone", "-q", &server.to_string_lossy(), &local.to_string_lossy()]);
        sh(&server, &["commit", "-q", "--allow-empty", "-m", "two"]);
        let two = sh(&server, &["rev-parse", "HEAD"]);
        sh(&server, &["commit", "-q", "--allow-empty", "-m", "three"]);
        let x = export(&server, &[&two]);
        let e = sync(&local, &tmp.path().join("d"), &x, false).unwrap_err();
        assert!(e.contains("fetch or pull"), "{e}");
    }

    #[test]
    fn names_are_one_safe_component() {
        assert_eq!(safe("../etc"), "-etc");
        assert_eq!(safe("fix-the-bug-3ac3d92c"), "fix-the-bug-3ac3d92c");
        assert_eq!(safe(".."), "session");
    }
}
