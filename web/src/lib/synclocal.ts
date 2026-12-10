// "Sync to this computer": unpack a session on a remote server into a worktree of the person's own clone
// (app/src/sync.rs, crates/atelier-local). Desktop app only, and only worth it when the server is elsewhere;
// on the same machine "Open in…" already reaches the worktree.

import type { SessionExport } from "../gen/SessionExport";
import type { SessionRow } from "../gen/SessionRow";
import { isLoopback, tauri } from "./openin";

/** The desktop host injects the server it started or chose; the phone has none. */
const desktop = () => !!tauri() && !!(window as unknown as { __ATELIER__?: unknown }).__ATELIER__;

export const canSyncLocal = (serverUrl: string) => desktop() && !isLoopback(serverUrl);

/** Names the local worktree: the session branch's last part (stable across renames), else the session id's tail. */
export function syncName(s: Pick<SessionRow, "id" | "workspace">): string {
  const b = s.workspace.branch;
  return b ? b.slice(b.lastIndexOf("/") + 1) : `session-${String(s.id).slice(-8)}`;
}

/** A first guess at the person's clone: the same folder name under their home. */
export function guessRepo(serverPath: string): string {
  const name = serverPath.replace(/\/+$/, "").split("/").pop();
  return name ? `~/${name}` : "";
}

const key = (project: string) => `atelier.localRepo.${project}`;

export function savedRepo(project: string): string | null {
  try {
    return localStorage.getItem(key(project));
  } catch {
    return null;
  }
}

export function saveRepo(project: string, path: string) {
  try {
    localStorage.setItem(key(project), path);
  } catch {
    // nowhere to remember it; asked again next time
  }
}

/** A refusal that lists files changed in the local worktree since the last sync, or null for any other error. */
export function changedHere(error: string): string[] | null {
  const lines = error.split("\n");
  return lines[0] === "CHANGED_HERE" ? lines.slice(1).filter(Boolean) : null;
}

export interface LocalRepo {
  repo: string;
  haves: string[];
}

export interface Synced {
  path: string;
  created: boolean;
}

function invoke<T>(cmd: string, args: Record<string, unknown>): Promise<T> {
  const t = tauri();
  if (!t) return Promise.reject(new Error("not available here"));
  // Tauri rejects with the command's error string, not an Error.
  return (t.invoke(cmd, args) as Promise<T>).catch((e: unknown) => Promise.reject(e instanceof Error ? e : new Error(String(e))));
}

export const localRepo = (repo: string) => invoke<LocalRepo>("local_repo", { repo });

export const syncLocal = (repo: string, name: string, x: SessionExport, force: boolean) =>
  invoke<Synced>("sync_local", { repo, name, bundle: x.bundle, bundleRef: x.bundle_ref, head: x.head, snapshot: x.snapshot, force });
