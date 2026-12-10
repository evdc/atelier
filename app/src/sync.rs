//! "Sync to this computer" (see `atelier-local`): Tauri commands over it, run off the main thread.

use std::path::PathBuf;

use atelier_local::{Export, LocalRepo, Synced};
use base64::Engine;

#[tauri::command]
pub async fn local_repo(repo: String) -> Result<LocalRepo, String> {
    blocking(move || atelier_local::local_repo(&repo)).await
}

/// Unpacks a `session.export` (its fields as the server sent them) into this machine's clone `repo`.
#[tauri::command]
pub async fn sync_local(
    repo: String,
    name: String,
    bundle: String,
    bundle_ref: String,
    head: String,
    snapshot: String,
    force: bool,
) -> Result<Synced, String> {
    blocking(move || {
        let bundle =
            base64::engine::general_purpose::STANDARD.decode(bundle).map_err(|e| format!("bad bundle: {e}"))?;
        let home = atelier_proto::local::home().ok_or("no home directory")?;
        let repo = PathBuf::from(repo);
        let dest = atelier_local::destination(&home, &repo, &name);
        let x = Export {
            repo: &repo,
            dest: &dest,
            name: &name,
            bundle: &bundle,
            bundle_ref: &bundle_ref,
            head: &head,
            snapshot: &snapshot,
        };
        atelier_local::apply(&x, force)
    })
    .await
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}
