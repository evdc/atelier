//! Disk GC for worktrees. Archiving releases a session's worktree only if nothing would be lost, and a pooled
//! worktree is kept warm for the next session; without a sweep both stay on disk indefinitely.

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use atelier_core::Actor;
use atelier_core::domain::WorkspaceMode;

use crate::rpc::{ARCHIVE_LOCK, remove_worktree};
use crate::{App, views, workspace};

/// How often the server sweeps, after a first pass shortly after start.
pub const INTERVAL: Duration = Duration::from_secs(3600);

/// Runs [`sweep`] until the server stops.
pub async fn run(app: App) {
    let mut stopping = app.stopping.subscribe();
    let mut wait = Duration::from_secs(60);
    loop {
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = stopping.wait_for(|s| *s) => return,
        }
        match sweep(&app, workspace::POOL_MAX_AGE).await {
            Ok(0) => {}
            Ok(n) => tracing::info!("worktree gc removed {n} worktree(s)"),
            Err(e) => tracing::warn!("worktree gc failed: {e:#}"),
        }
        wait = INTERVAL;
    }
}

/// One pass over every project. Returns how many worktrees or directories it deleted.
pub async fn sweep(app: &App, max_age: Duration) -> Result<usize> {
    // Archives and the sweep must not release the same worktree twice.
    let _archive = ARCHIVE_LOCK.lock().await;
    let projects = app.store.read(views::projects::list).await?;
    let sessions = app.store.read(|c| views::sessions::list(c, None)).await?;
    let mut removed = 0;

    // Archived owners whose worktree was kept (dirty or unmerged then) may be safe now: merged by hand, or
    // cleaned up. `remove_worktree` re-runs the same safety checks as an archive and re-checks `worktree_removed`.
    for s in sessions.iter().filter(|s| s.archived && s.workspace.mode == WorkspaceMode::Worktree) {
        let Some(p) = projects.iter().find(|p| p.id == s.project) else { continue };
        let read = sessions.iter().any(|r| {
            !r.archived && r.workspace.mode == WorkspaceMode::Shared && r.workspace.from.as_ref() == Some(&s.id)
        });
        if !read && remove_worktree(app, &Actor::Atelier, None, p, s).await?.removed {
            removed += 1;
        }
    }

    let in_use: Vec<String> = sessions.iter().filter(|s| !s.archived).map(|s| s.workspace.path.clone()).collect();
    for p in projects.iter().filter(|p| p.is_git) {
        let pool = app.config.worktrees_dir().join(p.id.as_str());
        match workspace::sweep_pool(Path::new(&p.path), &pool, &in_use, max_age).await {
            Ok(gone) => removed += gone.len(),
            Err(e) => tracing::warn!("pool gc for {} failed: {e:#}", p.name),
        }
    }
    Ok(removed)
}
