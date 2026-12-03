//! Mirrors every project's `.atelier/` into its `p/<project>` stream as `file.changed` events.
//!
//! [`ingest`] is the one way a file enters the log: it compares the file on disk with the `files` projection and
//! appends only if they differ, so repeated notifications, rescans and RPC writes of the same file are no-ops.
//! [`start`] scans every project once (catching edits made while the server was down), then watches them live.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use atelier_core::domain::{FileChanged, ProjectAdded, ProjectRemoved};
use atelier_core::{Actor, Event, NewEvent, ProjectId, stream};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::{App, views};

/// The directory of authored files, relative to a project root.
pub const DIR: &str = ".atelier";
/// Bigger files are not mirrored: their text would ride in every event.
pub const MAX_LEN: u64 = 256 * 1024;
/// Editors write a file as several syscalls; wait for the burst to end.
const DEBOUNCE: Duration = Duration::from_millis(100);

/// Whether a project-relative path (starting with `.atelier/`) is a file we mirror, judging by its names only.
pub fn counts(rel: &str) -> bool {
    rel.split('/').skip(1).all(|name| {
        !name.is_empty()
            && !name.starts_with('.')
            && !name.ends_with('~')
            && !name.ends_with(".swp")
            && !name.ends_with(".tmp")
    })
}

/// Most a `file.read` returns.
pub const READ_MAX: u64 = 1024 * 1024;

/// The text of `rel` inside `root`, for `file.read`. `rel` must be relative and, once symlinks are followed, still
/// inside `root`: a link that points out of the checkout is refused rather than followed.
pub async fn read_inside(root: &Path, rel: &str) -> Result<atelier_proto::FileText> {
    use std::path::Component;
    let r = Path::new(rel);
    if rel.is_empty() || rel.contains('\0') || !r.components().all(|c| matches!(c, Component::Normal(_))) {
        anyhow::bail!("{rel:?} isn't a path inside the project");
    }
    // `.env`, `.git/config` and the like aren't documents; only `.atelier` may lead with a dot.
    if r.components().enumerate().any(|(i, c)| {
        let n = c.as_os_str().to_string_lossy();
        n.starts_with('.') && !(i == 0 && n == DIR)
    }) {
        anyhow::bail!("{rel} isn't a document");
    }
    let outside = || anyhow::anyhow!("{rel} isn't inside the project");
    let root = tokio::fs::canonicalize(root).await.context("the project directory is gone")?;
    let full = tokio::fs::canonicalize(root.join(r)).await.map_err(|_| anyhow::anyhow!("no file {rel}"))?;
    if !full.starts_with(&root) {
        return Err(outside());
    }
    let meta = tokio::fs::metadata(&full).await?;
    if !meta.is_file() {
        anyhow::bail!("{rel} isn't a file");
    }
    if meta.len() > READ_MAX {
        anyhow::bail!("{rel} is over {} KB", READ_MAX / 1024);
    }
    let bytes = tokio::fs::read(&full).await?;
    if bytes.contains(&0) {
        anyhow::bail!("{rel} isn't a text file");
    }
    let text = String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{rel} isn't UTF-8 text"))?;
    Ok(atelier_proto::FileText { hash: format!("{:016x}", views::files::hash(&text)), text })
}

/// Folders never worth descending into outside a git repository: dependencies and build output.
const SKIP_DIRS: [&str; 6] = ["node_modules", "target", "dist", "build", "vendor", "__pycache__"];
const LIST_MAX_DEPTH: usize = 8;
/// Caps on `file.list`: Markdown only, and every file.
const LIST_MAX_DOCS: usize = 2000;
const LIST_MAX_ALL: usize = 20_000;

/// Whether `file.list` shows `rel`: no dot-names, except a leading `.atelier/` when listing every file (in the
/// Markdown listing the client has those from the `docs` view, live).
fn listed(rel: &str, all: bool) -> bool {
    rel.split('/').enumerate().all(|(i, n)| !n.is_empty() && (!n.starts_with('.') || (all && i == 0 && n == DIR)))
        && (all || is_md(rel))
}

fn is_md(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.len() > 3 && name.to_ascii_lowercase().ends_with(".md")
}

/// Files under `root` as sorted relative paths: Markdown only, or every file with `all`. In a git work tree it's
/// what git tracks plus untracked files it doesn't ignore; elsewhere a bounded walk that skips dependency/build
/// folders and symlinked folders (which could loop or leave the checkout).
pub async fn list(root: &Path, all: bool) -> Result<atelier_proto::FilePaths> {
    let cap = if all { LIST_MAX_ALL } else { LIST_MAX_DOCS };
    let ls = ["ls-files", "-z", "--cached", "--others", "--exclude-standard"];
    let mut paths = match crate::workspace::git_raw(root, &ls).await {
        Ok(out) => out.split('\0').filter(|p| listed(p, all)).map(str::to_owned).collect(),
        Err(_) => walk_listing(root, all, cap).await?,
    };
    paths.sort();
    paths.dedup();
    let truncated = paths.len() > cap;
    paths.truncate(cap);
    Ok(atelier_proto::FilePaths { paths, truncated })
}

/// Up to `cap + 1` listed files under `root`, so the caller can tell the cap was hit.
async fn walk_listing(root: &Path, all: bool, cap: usize) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    let mut stack = vec![(String::new(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(mut rd) = tokio::fs::read_dir(root.join(&dir)).await else { continue };
        while let Some(e) = rd.next_entry().await? {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if dir.is_empty() { name.clone() } else { format!("{dir}/{name}") };
            let Ok(ty) = e.file_type().await else { continue };
            if ty.is_dir() {
                let shown = !name.starts_with('.') || (all && rel == DIR);
                if shown && depth < LIST_MAX_DEPTH && !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push((rel, depth + 1));
                }
                continue;
            }
            // `metadata` follows links: a link to a file counts, and `file.read` still refuses it if it leaves the root.
            if listed(&rel, all) && tokio::fs::metadata(e.path()).await.is_ok_and(|m| m.is_file()) {
                paths.push(rel);
                if paths.len() > cap {
                    return Ok(paths);
                }
            }
        }
    }
    Ok(paths)
}

/// One mutex per project, so a watcher ingest and an RPC write of the same file can't both append.
#[derive(Default)]
pub struct Locks(Mutex<HashMap<ProjectId, Arc<tokio::sync::Mutex<()>>>>);

impl Locks {
    async fn lock(&self, project: &ProjectId) -> tokio::sync::OwnedMutexGuard<()> {
        let m = self.0.lock().unwrap().entry(project.clone()).or_default().clone();
        m.lock_owned().await
    }
}

async fn root_of(app: &App, project: &ProjectId) -> Result<PathBuf> {
    let id = project.0.clone();
    let row = app.store.read(move |c| views::projects::get(c, &id)).await?;
    Ok(row.context("no such project")?.path.into())
}

/// Bring `rel_path` (relative to the project root, `/`-separated, under `.atelier/`) in line with the disk.
/// Appends one `file.changed` if the file is new, changed or gone; `None` if the log already has it.
pub async fn ingest(app: &App, project: &ProjectId, rel_path: &str, actor: Actor) -> Result<Option<Arc<Event>>> {
    let root = root_of(app, project).await?;
    ingest_in(app, project, &root, rel_path, actor).await
}

/// Rewrites `rel` (under `.atelier/`) from its current text, `None` if it doesn't exist, and logs the result.
///
/// `f` runs under the project's lock, so no other write or ingest of the project can interleave with the
/// read-modify-write. The new text is written atomically and then ingested as `actor`, so the event lands now and
/// the watcher's later notification is a no-op.
pub async fn rewrite(
    app: &App,
    project: &ProjectId,
    rel: &str,
    actor: Actor,
    f: impl FnOnce(Option<&str>) -> Result<String>,
) -> Result<Option<Arc<Event>>> {
    let root = root_of(app, project).await?;
    check_rel(rel)?;
    let _guard = app.file_locks.lock(project).await;
    let abs = root.join(rel);
    let current = match tokio::fs::read(&abs).await {
        Ok(bytes) => Some(String::from_utf8(bytes).with_context(|| format!("{rel} is not UTF-8"))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("reading {rel}")),
    };
    let next = f(current.as_deref())?;
    write_atomic(&abs, next.as_bytes()).await.with_context(|| format!("writing {rel}"))?;
    ingest_locked(app, project, &root, rel, actor).await
}

/// Temp file in the same directory, then rename: readers see the old file or the new one, never half of each.
async fn write_atomic(abs: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = abs.parent().ok_or_else(|| std::io::Error::other("no parent directory"))?;
    tokio::fs::create_dir_all(dir).await?;
    let name = abs.file_name().unwrap_or_default().to_string_lossy();
    // Dot-prefixed and `.tmp`-suffixed, so the watcher never mirrors it.
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    tokio::fs::write(&tmp, bytes).await?;
    tokio::fs::rename(&tmp, abs).await.inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

fn check_rel(rel: &str) -> Result<()> {
    anyhow::ensure!(
        rel.strip_prefix(DIR).is_some_and(|r| r.starts_with('/')) && !rel.split('/').any(|s| s == ".."),
        "{rel} is not under {DIR}/"
    );
    Ok(())
}

async fn ingest_in(app: &App, project: &ProjectId, root: &Path, rel: &str, actor: Actor) -> Result<Option<Arc<Event>>> {
    check_rel(rel)?;
    let _guard = app.file_locks.lock(project).await;
    ingest_locked(app, project, root, rel, actor).await
}

/// [`ingest_in`] for a caller already holding the project's lock.
async fn ingest_locked(
    app: &App,
    project: &ProjectId,
    root: &Path,
    rel: &str,
    actor: Actor,
) -> Result<Option<Arc<Event>>> {
    let text = read_text(&root.join(rel), rel).await;
    let (id, path) = (project.0.clone(), rel.to_owned());
    let known = app.store.read(move |c| views::files::hash_of(c, &id, &path)).await?;
    let unchanged = match (&text, known) {
        (Some(t), Some(h)) => views::files::hash(t) == h,
        (None, None) => true,
        _ => false,
    };
    if unchanged {
        return Ok(None);
    }
    let body = FileChanged { path: rel.to_owned(), text };
    Ok(Some(app.store.append_one(NewEvent::new(stream::project(project), actor, &body)).await?))
}

/// The file's text, or `None` if it's gone or not something we mirror.
async fn read_text(abs: &Path, rel: &str) -> Option<String> {
    if !counts(rel) {
        return None;
    }
    let meta = tokio::fs::symlink_metadata(abs).await.ok()?;
    if !meta.is_file() {
        return None;
    }
    if meta.len() > MAX_LEN {
        tracing::warn!("{rel} is over {} KB; not mirrored", MAX_LEN / 1024);
        return None;
    }
    String::from_utf8(tokio::fs::read(abs).await.ok()?).ok()
}

/// Ingest everything at or under `rel` on disk, and delete what the log has there but the disk doesn't.
pub async fn rescan(app: &App, project: &ProjectId, rel: &str) -> Result<usize> {
    let root = root_of(app, project).await?;
    let (abs, start) = (root.join(rel), rel.to_owned());
    let mut paths: BTreeSet<String> = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        walk(&abs, &start, &mut out);
        out
    })
    .await?
    .into_iter()
    .collect();
    let (id, prefix) = (project.0.clone(), rel.to_owned());
    paths.extend(app.store.read(move |c| views::files::paths_under(c, &id, &prefix)).await?);
    let mut appended = 0;
    for p in paths {
        appended += ingest_in(app, project, &root, &p, Actor::Atelier).await?.is_some() as usize;
    }
    Ok(appended)
}

fn walk(abs: &Path, rel: &str, out: &mut Vec<String>) {
    let Ok(meta) = std::fs::symlink_metadata(abs) else { return };
    if meta.is_file() {
        out.push(rel.to_owned());
    } else if meta.is_dir()
        && let Ok(entries) = std::fs::read_dir(abs)
    {
        for e in entries.flatten() {
            let Ok(name) = e.file_name().into_string() else { continue };
            if !name.starts_with('.') {
                walk(&e.path(), &format!("{rel}/{name}"), out);
            }
        }
    }
}

struct Watched {
    root: PathBuf,
    watcher: RecommendedWatcher,
    /// Whether `.atelier/` itself is watched (it may not exist yet; the root is watched for it to appear).
    deep: bool,
}

struct Watches {
    app: App,
    tx: mpsc::UnboundedSender<(ProjectId, PathBuf)>,
    projects: HashMap<ProjectId, Watched>,
}

/// Scan every project, then keep them mirrored until the server stops. Returns once the scan is done.
pub async fn start(app: &App) -> Result<()> {
    let (tx, rx) = mpsc::unbounded_channel();
    // Subscribe before listing so a project added in between is seen by one or both (`add` is idempotent).
    let feed = app.store.subscribe();
    let mut w = Watches { app: app.clone(), tx, projects: HashMap::new() };
    for p in app.store.read(views::projects::list).await? {
        w.add(p.id, p.path.into()).await;
    }
    tokio::spawn(w.run(rx, feed));
    Ok(())
}

impl Watches {
    /// Watch first, then scan: a change landing in between is then caught twice rather than never.
    async fn add(&mut self, id: ProjectId, root: PathBuf) {
        if self.projects.contains_key(&id) {
            return;
        }
        let (tx, pid) = (self.tx.clone(), id.clone());
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
            Ok(ev) if !matches!(ev.kind, EventKind::Access(_)) => {
                for p in ev.paths {
                    let _ = tx.send((pid.clone(), p));
                }
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("file watcher: {e}"),
        });
        let mut watcher = match watcher {
            Ok(w) => w,
            Err(e) => return tracing::warn!("can't watch {}: {e}", root.display()),
        };
        if let Err(e) = watcher.watch(&root, RecursiveMode::NonRecursive) {
            tracing::warn!("can't watch {}: {e}", root.display());
        }
        let mut w = Watched { root, watcher, deep: false };
        sync_deep(&mut w);
        self.projects.insert(id.clone(), w);
        if let Err(e) = rescan(&self.app, &id, DIR).await {
            tracing::warn!("scanning {DIR}/ of {id}: {e:#}");
        }
        // The repository may have been created or fixed while the server wasn't watching.
        refresh_git(&self.app, &id).await;
    }

    async fn run(
        mut self,
        mut rx: mpsc::UnboundedReceiver<(ProjectId, PathBuf)>,
        mut feed: tokio::sync::broadcast::Receiver<Arc<atelier_store::Commit>>,
    ) {
        use tokio::sync::broadcast::error::RecvError;
        let mut stopping = self.app.stopping.subscribe();
        let mut pending: HashMap<(ProjectId, String), Instant> = HashMap::new();
        loop {
            let next = pending.values().min().copied();
            tokio::select! {
                _ = async { let _ = stopping.wait_for(|s| *s).await; } => return,
                Some((id, path)) = rx.recv() => {
                    if let Some(rel) = self.relative(&id, &path).or_else(|| self.is_dot_git(&id, &path).then(|| GIT.into())) {
                        pending.insert((id, rel), Instant::now() + DEBOUNCE);
                    }
                }
                commit = feed.recv() => match commit {
                    Ok(c) => {
                        for ev in &c.events {
                            if let Some(Ok(p)) = ev.parse::<ProjectAdded>() {
                                self.add(p.id, p.path.into()).await;
                            } else if let Some(Ok(p)) = ev.parse::<ProjectRemoved>() {
                                self.projects.remove(&p.id);
                                pending.retain(|(id, _), _| *id != p.id);
                            }
                        }
                    }
                    Err(RecvError::Lagged(_)) => self.resync().await,
                    Err(RecvError::Closed) => return,
                },
                _ = tokio::time::sleep_until(next.unwrap_or_else(|| Instant::now() + Duration::from_secs(3600))), if next.is_some() => {
                    let now = Instant::now();
                    let due: Vec<_> = pending.iter().filter(|(_, at)| **at <= now).map(|(k, _)| k.clone()).collect();
                    for key in due {
                        pending.remove(&key);
                        self.settle(&key.0, &key.1).await;
                    }
                }
            }
        }
    }

    /// After missing commits: make the watched set match the projects table.
    async fn resync(&mut self) {
        let Ok(rows) = self.app.store.read(views::projects::list).await else { return };
        self.projects.retain(|id, _| rows.iter().any(|r| r.id == *id));
        for r in rows {
            self.add(r.id, r.path.into()).await;
        }
    }

    /// `path` relative to the project root as `/`-joined text, if it's at or under `.atelier/`.
    fn relative(&self, id: &ProjectId, path: &Path) -> Option<String> {
        let w = self.projects.get(id)?;
        let rel = path.strip_prefix(&w.root).ok()?;
        let rel = rel.components().map(|c| c.as_os_str().to_str()).collect::<Option<Vec<_>>>()?.join("/");
        (rel == DIR || rel.strip_prefix(DIR).is_some_and(|r| r.starts_with('/'))).then_some(rel)
    }

    fn is_dot_git(&self, id: &ProjectId, path: &Path) -> bool {
        self.projects.get(id).is_some_and(|w| path == w.root.join(GIT))
    }

    async fn settle(&mut self, id: &ProjectId, rel: &str) {
        if rel == GIT {
            return refresh_git(&self.app, id).await;
        }
        let Some(w) = self.projects.get_mut(id) else { return };
        let was_deep = w.deep;
        sync_deep(w);
        // `.atelier/` appearing or disappearing means everything under it may have changed.
        let rel = if w.deep != was_deep { DIR } else { rel };
        if let Err(e) = rescan(&self.app, id, rel).await {
            tracing::warn!("ingesting {rel} of {id}: {e:#}");
        }
    }
}

/// `.git` appearing at a project's root (`git init`) or going away can change whether it's a repository.
const GIT: &str = ".git";

async fn refresh_git(app: &App, id: &ProjectId) {
    let res = async {
        let mut p = crate::rpc::project_row(app, id.as_str()).await?;
        crate::rpc::refresh_git(app, None, &mut p).await
    };
    if let Err(e) = res.await {
        tracing::warn!("checking git for {id}: {e:#}");
    }
}

/// Make the recursive watch on `.atelier/` match whether the directory exists.
fn sync_deep(w: &mut Watched) {
    let dir = w.root.join(DIR);
    let exists = dir.is_dir();
    if exists && !w.deep {
        w.deep = w.watcher.watch(&dir, RecursiveMode::Recursive).is_ok();
    } else if !exists && w.deep {
        let _ = w.watcher.unwatch(&dir);
        w.deep = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_rules() {
        for ok in [".atelier/tickets/AT-035.md", ".atelier/board.toml", ".atelier/a/b/c.txt"] {
            assert!(counts(ok), "{ok}");
        }
        for skip in [
            ".atelier/.DS_Store",
            ".atelier/tickets/.hidden.md",
            ".atelier/a.md~",
            ".atelier/a.md.swp",
            ".atelier/a.tmp",
            ".atelier/.git/config",
            ".atelier//x",
        ] {
            assert!(!counts(skip), "{skip}");
        }
    }
}
