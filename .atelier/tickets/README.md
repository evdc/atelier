# Tickets

One file per work item: front matter, then **Context → Goal → Scope → Design notes → Acceptance → Out of scope**.
Written to be picked up cold by an agent: read the ticket, then the files it names, then `CLAUDE.md`.

`status`: open | in-progress | done. `size`: S (≤ half a day), M (≤ 2 days), L (split it first).
`depends`: tickets that must land first. Milestones are in `DESIGN.md` §9.

| id | title | ms | size | depends |
|---|---|---|---|---|
| AT-001 | Markdown in the transcript | M1 | M | |
| AT-002 | Long transcripts stay smooth (virtualization) | M1 | M | AT-001 |
| AT-003 | Rich tool views: diffs, output, highlighting | M1 | M | AT-001 |
| AT-004 | Import Claude Code history for added projects | M1 | M | |
| AT-005 | Reap idle agent processes | M1 | S | |
| AT-006 | Blob store for large payloads | M1 | M | |
| AT-007 | "Always allow" and deny-with-reason | M1 | S | |
| AT-008 | Usage, limits and context in the session header | M1 | S | |
| AT-009 | Keyboard: palette, shortcuts, focus | M1 | M | |
| AT-010 | Worktree lifecycle: changes, cleanup, open-in | M1 | M | |
| AT-011 | Run atelierd as a login agent; bundle it | M2 | M | |
| AT-012 | Remote access over Tailscale (address in Settings) | M2 | M | AT-011 |
| AT-013 | iOS client | M2 | L | AT-012 |
| AT-014 | Notify when a session needs you | M2 | S | |
| AT-015 | Instant cold start (client event cache) | M2 | M | |
| AT-016 | Codex driver | M3 | L | |
| AT-017 | Session titles (rename, agent-written) | M1 | S | |
| AT-018 | Add-project: browse the server's directories | M1 | S | |
| AT-019 | CI | — | S | |
| AT-020 | Store benchmarks and the prefix-scan index | — | S | |
| AT-021 | iOS shell (Tauri iOS target) | M2 | M | |
| AT-022 | Phone layout pass + "Waiting on you" home | M2 | M | |
| AT-023 | iOS on a real device: reconnect, data budget, TestFlight | M2 | S | AT-012, AT-021, AT-022 |
| AT-024 | Search sessions: full-text index (BM25), RPC and UI | M1 | M | |
| AT-025 | Search sessions: semantic index and hybrid ranking | M1 | M | AT-024 |
| AT-026 | Atelier MCP server: agent identity, `sessions` and `read` tools | M4 | M | |
| AT-027 | MCP `search` tool over session search | M4 | S | AT-024, AT-026 |
| AT-028 | Messages between sessions (`send`) | M4 | M | AT-026 |
| AT-029 | `spawn`: agents start child sessions | M9 | M | AT-026, AT-028, AT-033 |
| AT-030 | `ask`: synchronous questions to another session | M4 | M | AT-028 |
| AT-031 | Ask a fork: question a session without spending its context | M5 | M | AT-030, AT-033 |
| AT-032 | Budgets for session trees | M9 | S | AT-029 |
| AT-033 | Workspaces from other sessions: share (read-only) and branch-from | M4 | M | |
| AT-035 | Watch `.atelier/`: file changes become `file.changed` events | M4 | M | |
| AT-036 | Tickets projection and the `tickets` view | M4 | M | AT-035 |
| AT-037 | Board config: statuses and columns in `.atelier/board.json` | M4 | S | AT-035 |
| AT-038 | Write paths: `ticket.update` and `board.update` RPCs | M4 | S | AT-036, AT-037 |
| AT-039 | Tickets board view (read-only) | M4 | M | AT-036, AT-037 |
| AT-040 | Drag tickets between columns | M4 | M | AT-038, AT-039 |
| AT-041 | Customize board columns and statuses | M4 | M | AT-038, AT-039 |
| AT-042 | Ticket details: document view, fields, live checklist | M4 | M | AT-036, AT-038, AT-039 |
| AT-043 | Edit document source (CodeMirror 6, merge-in of agent edits) | M4 | M | AT-042 |
| AT-044 | Documents: any Markdown file in .atelier/ and the repo | M4 | M | AT-042 |
| AT-045 | Tickets hold sessions: start from a ticket, sessions on a ticket | M4 | M | AT-042 |
| AT-046 | Document history: who changed what, and since you last looked | M6 | M | AT-042 |
| AT-047 | Comments on files: events, anchoring, margin, agents | M7 | M | AT-042, AT-044, AT-049 |
| AT-048 | Sync a remote session to this computer | M2 | M | AT-012 |
| AT-049 | Links: `at://` addresses, the link index, backlinks | M4 | L | AT-035, AT-045 |
| AT-050 | Send a file's comments to a session as a review | M7 | M | AT-047 |
| AT-051 | Slow loads: liveness, NODELAY, priority, bytes (diagnosis) | M2 | L | |
