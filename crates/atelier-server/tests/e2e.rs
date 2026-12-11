//! End to end over a real WebSocket, with a scripted stand-in for `claude`
//! (`atelier-driver/tests/fixtures/fake-claude.sh`).

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use atelier_server::tailnet::PeerAuth;
use atelier_server::{App, Config};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../atelier-driver/tests/fixtures/fake-claude.sh");

struct Client {
    ws: Ws,
    next_id: u32,
    seen: Vec<Value>,
}

impl Client {
    async fn connect(addr: std::net::SocketAddr, token: &str) -> Self {
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await.unwrap();
        let mut c = Client { ws, next_id: 1, seen: Vec::new() };
        c.send(json!({"t": "hello", "protocol": 1, "client": "e2e", "token": token})).await;
        c.until(|m| m["t"] == "welcome").await;
        c
    }

    async fn send(&mut self, v: Value) {
        self.ws.send(Message::Text(v.to_string().into())).await.unwrap();
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"t": "rpc", "id": id, "call": {"method": method, "params": params}})).await;
        let reply = self.until(|m| m["id"] == id && (m["t"] == "result" || m["t"] == "error")).await;
        assert_eq!(reply["t"], "result", "{method} failed: {reply}");
        reply["ok"].clone()
    }

    /// Like `until`, but first looks at frames received since `from` (an index into `seen`).
    async fn until_after(&mut self, from: usize, pred: impl Fn(&Value) -> bool) -> Value {
        if let Some(m) = self.seen[from..].iter().find(|m| pred(m)) {
            return m.clone();
        }
        self.until(pred).await
    }

    /// Read frames until one matches (keeping all of them in `seen`).
    async fn until(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let frame = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .unwrap_or_else(|_| panic!("timed out; seen: {:#?}", self.seen))
                .unwrap()
                .unwrap();
            let Message::Text(t) = frame else { continue };
            let v: Value = serde_json::from_str(&t).unwrap();
            self.seen.push(v.clone());
            if pred(&v) {
                return v;
            }
        }
    }

    fn event_kinds(&self) -> Vec<String> {
        self.seen
            .iter()
            .filter(|m| m["t"] == "events")
            .flat_map(|m| m["events"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap().to_owned()))
            .collect()
    }
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git").arg("-C").arg(dir).args(args).status().unwrap().success();
    assert!(ok, "git {args:?}");
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn git_out_path(dir: &Path, arg: &str) -> PathBuf {
    let out = git_out(dir, &["rev-parse", arg]);
    let p = PathBuf::from(&out);
    if p.is_absolute() { p } else { dir.join(p) }
}

fn session_row_matches(m: &Value, pred: impl Fn(&Value) -> bool) -> bool {
    m["t"] == "patch" && m["upsert"].as_array().is_some_and(|rows| rows.iter().any(&pred))
}

#[tokio::test]
async fn session_lifecycle_over_websocket() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);

    let config = Config {
        home: tmp.path().join("home"),
        listen: "127.0.0.1:0".parse().unwrap(),
        listen_tailscale: false,
        tailscale_bin: "false".into(),
        claude_bin: FAKE.into(),
        claude_home: tmp.path().join("claude"),
        idle_timeout: Duration::from_secs(600),
        auto_title: false,
        shell: Some("/bin/sh".into()),
        spawn: Default::default(),
        token: Some("secret".into()),
    };
    std::fs::create_dir_all(&config.home).unwrap();
    let app = App::start(config).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(axum::serve(listener, app.router()).into_future());

    // A wrong token is refused.
    {
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await.unwrap();
        ws.send(Message::Text(json!({"t":"hello","protocol":1,"client":"x","token":"nope"}).to_string().into()))
            .await
            .unwrap();
        let Some(Ok(Message::Text(t))) = ws.next().await else { panic!() };
        assert!(t.contains("unauthorized"));
    }

    let mut c = Client::connect(addr, "secret").await;

    // Projects view: empty snapshot, then the added project arrives as a patch.
    c.send(json!({"t": "watch", "id": 1, "view": "projects"})).await;
    let snap = c.until(|m| m["t"] == "snapshot").await;
    assert_eq!(snap["rows"], json!([]));
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    let patch = c.until(|m| m["t"] == "patch" && m["watch"] == 1).await;
    assert_eq!(patch["upsert"][0]["is_git"], true);

    // Adding the same path again returns the existing project.
    let again = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await;
    assert_eq!((again["id"].clone(), again["existing"].clone()), (project.clone(), json!(true)));

    // A session in a fresh worktree; the fake agent stops at a permission request.
    c.send(json!({"t": "watch", "id": 2, "view": "sessions", "scope": project})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 2).await;
    let created = c
        .rpc("session.create", json!({"project": project, "prompt": "Say hi\nthen list files", "ticket": "AT-045"}))
        .await;
    let (sid, stream) = (created["id"].clone(), created["stream"].as_str().unwrap().to_owned());

    let row = c.until(|m| session_row_matches(m, |r| r["status"] == "waiting")).await;
    let row = &row["upsert"][0];
    assert_eq!(row["title"], "Say hi");
    assert_eq!(row["pending"], 1);
    assert_eq!(row["ticket"], "AT-045");
    assert_eq!(row["workspace"]["mode"], "worktree");
    assert!(row["workspace"]["branch"].as_str().unwrap().starts_with("atelier/say-hi-"));
    assert!(Path::new(row["workspace"]["path"].as_str().unwrap()).join(".git").exists());

    // Subscribe to the session from the start: history, then live.
    c.send(json!({"t": "sub", "id": 3, "filter": {"stream": stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live" && m["sub"] == 3).await;
    let req = c
        .seen
        .iter()
        .filter(|m| m["t"] == "events")
        .flat_map(|m| m["events"].as_array().unwrap().clone())
        .find(|e| e["kind"] == "permission.requested")
        .expect("permission request in history");
    let request_id = req["body"]["request_id"].clone();

    c.rpc("session.answer", json!({"session": sid, "request_id": request_id, "decision": {"behavior": "allow"}})).await;
    c.until(|m| session_row_matches(m, |r| r["status"] == "idle" && r["turns"] == 1)).await;

    // Answering twice is refused.
    c.send(json!({"t": "rpc", "id": 99, "call": {"method": "session.answer",
        "params": {"session": sid, "request_id": request_id, "decision": {"behavior": "allow"}}}}))
        .await;
    let dup = c.until(|m| m["id"] == 99).await;
    assert_eq!(dup["t"], "error");

    c.rpc("session.stop", json!({"session": sid})).await;
    c.until(|m| session_row_matches(m, |r| r["alive"] == false)).await;
    // The row can arrive before the event that caused it, so wait for the event itself.
    if !c.event_kinds().iter().any(|k| k == "process.exited") {
        c.until(|m| {
            m["t"] == "events" && m["events"].as_array().unwrap().iter().any(|e| e["kind"] == "process.exited")
        })
        .await;
    }

    let kinds = c.event_kinds();
    for k in [
        "session.created",
        "user.message",
        "process.started",
        "cc.system",
        "cc.assistant",
        "permission.requested",
        "permission.answered",
        "turn.ended",
        "process.exited",
    ] {
        assert!(kinds.iter().any(|x| x == k), "missing {k} in {kinds:?}");
    }
    assert!(!kinds.iter().any(|k| k == "cc.stream_event"), "deltas must not be persisted");

    // A restarted server finds no orphans (the process exit was recorded).
    drop(c);
    app.supervisor.shutdown().await;
}

/// The `(kind, body)` pairs of one `events` frame.
fn kinds_in(frame: &Value) -> Vec<(String, Value)> {
    frame["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["kind"].as_str().unwrap().to_owned(), e["body"].clone()))
        .collect()
}

/// Create a project and a session in it, and watch that project's sessions.
/// Returns the project id, the session id and its stream.
async fn session_in_project(c: &mut Client, repo: &Path, prompt: &str) -> (Value, Value, String) {
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    c.send(json!({"t": "watch", "id": 2, "view": "sessions", "scope": project})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 2).await;
    let created = c.rpc("session.create", json!({"project": project, "prompt": prompt})).await;
    let (sid, stream) = (created["id"].clone(), created["stream"].as_str().unwrap().to_owned());
    c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["status"] == "waiting")).await;
    (project, sid, stream)
}

/// The titles `session.renamed` events carry in a session's stream, in order.
async fn renamed_titles(c: &mut Client, stream: &str) -> Vec<(String, String)> {
    c.send(json!({"t": "sub", "id": 9, "filter": {"stream": stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live" && m["sub"] == 9).await;
    c.seen
        .iter()
        .filter(|m| m["t"] == "events")
        .flat_map(|m| m["events"].as_array().unwrap().clone())
        .filter(|e| e["kind"] == "session.renamed")
        .map(|e| (e["actor"].as_str().unwrap().to_owned(), e["body"]["title"].as_str().unwrap().to_owned()))
        .collect()
}

#[tokio::test]
async fn background_tasks_keep_an_idle_process() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);

    let (app, addr) = boot(tmp.path(), Duration::from_secs(1)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    c.send(json!({"t": "watch", "id": 2, "view": "sessions", "scope": project})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 2).await;

    // The turn ends with a task still running for three seconds: idle, but not to be reaped.
    let created = c.rpc("session.create", json!({"project": project, "prompt": "run the tests BG:3"})).await;
    let (sid, stream) = (created["id"].clone(), created["stream"].as_str().unwrap().to_owned());
    c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["status"] == "idle" && r["background"] == 1)).await;
    c.send(json!({"t": "sub", "id": 3, "filter": {"stream": stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live" && m["sub"] == 3).await;
    tokio::time::sleep(Duration::from_millis(2000)).await;
    c.rpc("session.changes", json!({"session": sid})).await;
    assert!(!c.event_kinds().iter().any(|k| k == "process.exited"), "reaped with a background task running");

    // The task finishes and the agent reports on its own; only then is the process idle.
    c.until(|m| {
        session_row_matches(m, |r| r["id"] == sid && r["status"] == "idle" && r["turns"] == 2 && r["background"] == 0)
    })
    .await;
    let kinds = c.event_kinds();
    assert!(kinds.iter().any(|k| k == "agent.background"), "{kinds:?}");
    // Two turns from one message: the agent started the second itself, and the log says so.
    let count = |kind: &str| kinds.iter().filter(|k| *k == kind).count();
    assert_eq!((count("user.message"), count("turn.started")), (1, 2), "{kinds:?}");
    let frame = c.until(|m| m["t"] == "events" && kinds_in(m).iter().any(|(k, _)| k == "process.exited")).await;
    let (_, exited) = kinds_in(&frame).into_iter().find(|(k, _)| k == "process.exited").unwrap();
    assert_eq!(exited["detail"], json!("idle"));
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn idle_process_is_reaped_and_resumed_on_next_message() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);

    // A one-second timeout: the reaper runs every second.
    let (app, addr) = boot(tmp.path(), Duration::from_secs(1)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    c.send(json!({"t": "watch", "id": 2, "view": "sessions", "scope": project})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 2).await;

    let created = c.rpc("session.create", json!({"project": project, "prompt": "first"})).await;
    let (sid, stream) = (created["id"].clone(), created["stream"].as_str().unwrap().to_owned());
    c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["status"] == "waiting")).await;
    c.send(json!({"t": "sub", "id": 3, "filter": {"stream": stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live" && m["sub"] == 3).await;

    // Waiting on a permission request is not idle, however long it waits.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    c.rpc("session.changes", json!({"session": sid})).await;
    assert!(!c.event_kinds().iter().any(|k| k == "process.exited"), "reaped while waiting");

    let request_id = c
        .seen
        .iter()
        .filter(|m| m["t"] == "events")
        .flat_map(kinds_in)
        .rfind(|(k, _)| k == "permission.requested")
        .expect("permission request")
        .1["request_id"]
        .clone();
    c.rpc("session.answer", json!({"session": sid, "request_id": request_id, "decision": {"behavior": "allow"}})).await;
    c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["status"] == "idle" && r["turns"] == 1)).await;

    // Idle now: the reaper stops the process, and the log says why.
    let frame = c.until(|m| m["t"] == "events" && kinds_in(m).iter().any(|(k, _)| k == "process.exited")).await;
    let (_, exited) = kinds_in(&frame).into_iter().find(|(k, _)| k == "process.exited").unwrap();
    assert_eq!((exited["reason"].clone(), exited["detail"].clone()), (json!("stopped"), json!("idle")));
    c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["alive"] == false && r["status"] == "idle")).await;

    // The next message starts a new process that resumes the conversation.
    c.rpc("session.send", json!({"session": sid, "text": "second"})).await;
    let second =
        c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["status"] == "waiting" && r["alive"] == true)).await;
    assert_eq!(second["upsert"][0]["turns"], 1);
    let request_id = c
        .seen
        .iter()
        .filter(|m| m["t"] == "events")
        .flat_map(kinds_in)
        .rfind(|(k, _)| k == "permission.requested")
        .unwrap()
        .1["request_id"]
        .clone();
    c.rpc("session.answer", json!({"session": sid, "request_id": request_id, "decision": {"behavior": "allow"}})).await;
    c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["status"] == "idle" && r["turns"] == 2)).await;

    let resumed: Vec<Value> = c
        .seen
        .iter()
        .filter(|m| m["t"] == "events")
        .flat_map(kinds_in)
        .filter(|(k, _)| k == "cc.system")
        .map(|(_, b)| b["resumed"].clone())
        .collect();
    assert_eq!(resumed, vec![json!(false), json!(true)]);

    c.rpc("session.stop", json!({"session": sid})).await;
    c.until(|m| session_row_matches(m, |r| r["alive"] == false)).await;
    drop(c);
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn session_rename_over_websocket() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);

    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let (_, sid, stream) = session_in_project(&mut c, &repo, "Fix the login bug").await;

    // The new title is trimmed and arrives as a row patch.
    c.rpc("session.rename", json!({"session": sid, "title": "  Login rate limits  "})).await;
    c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["title"] == "Login rate limits")).await;

    let why = rpc_err(&mut c, "session.rename", json!({"session": sid, "title": "   "})).await;
    assert!(why.contains("empty"), "{why}");
    let why = rpc_err(&mut c, "session.rename", json!({"session": sid, "title": "x".repeat(201)})).await;
    assert!(why.contains("longer"), "{why}");
    // A method this server doesn't know (a newer client's) is answered with an error, not ignored.
    let why = rpc_err(&mut c, "no.such.method", json!({})).await;
    assert!(why.contains("older than this app"), "{why}");

    // The turn ends (the fake agent's request id is "r1"); the name holds.
    c.rpc("session.answer", json!({"session": sid, "request_id": "r1", "decision": {"behavior": "allow"}})).await;
    c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["status"] == "idle")).await;
    let last = c.seen.iter().rev().find(|m| session_row_matches(m, |r| r["id"] == sid)).unwrap().clone();
    assert_eq!(last["upsert"][0]["title"], "Login rate limits");

    // The rename is in the log, as the person's.
    assert_eq!(renamed_titles(&mut c, &stream).await, vec![("user".into(), "Login rate limits".into())]);
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn archived_session_can_be_unarchived_but_not_resumed_without_its_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);

    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let (_, sid, _) = session_in_project(&mut c, &repo, "Tidy the README").await;
    c.rpc("session.answer", json!({"session": sid, "request_id": "r1", "decision": {"behavior": "allow"}})).await;
    c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["status"] == "idle")).await;

    // Clean worktree: archiving removes it. Patches that arrive while an rpc is awaited are
    // already in `seen`, so each wait starts from the frames received after its own call.
    let mark = c.seen.len();
    let archived = c.rpc("session.archive", json!({"session": sid})).await;
    assert_eq!(archived["removed"], true, "{archived}");
    c.until_after(mark, |m| session_row_matches(m, |r| r["id"] == sid && r["archived"] == true)).await;

    let mark = c.seen.len();
    c.rpc("session.unarchive", json!({"session": sid})).await;
    c.until_after(mark, |m| session_row_matches(m, |r| r["id"] == sid && r["archived"] == false)).await;

    // The worktree is gone, so a new message is refused before anything is logged.
    let why = rpc_err(&mut c, "session.send", json!({"session": sid, "text": "hello again"})).await;
    assert!(why.contains("worktree was removed"), "{why}");
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn auto_title_names_session_after_first_turn() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);

    // The fake answers the one-shot titler with a fixed title, so this needs no network.
    let (app, addr) = boot_with(tmp.path(), Duration::from_secs(600), true).await;
    let mut c = Client::connect(addr, "secret").await;
    let (_, sid, stream) = session_in_project(&mut c, &repo, "Fix the login bug").await;
    assert_eq!(
        c.seen.iter().rev().find(|m| session_row_matches(m, |r| r["id"] == sid)).unwrap()["upsert"][0]["title"],
        "Fix the login bug"
    );

    c.rpc("session.answer", json!({"session": sid, "request_id": "r1", "decision": {"behavior": "allow"}})).await;
    c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["title"] == "Login rate limits")).await;
    assert_eq!(renamed_titles(&mut c, &stream).await, vec![("atelier".into(), "Login rate limits".into())]);
    app.supervisor.shutdown().await;
}

/// Stands in for `tailscale whois`: trusts exactly the listed addresses.
struct FakeTailnet(Vec<IpAddr>);

impl PeerAuth for FakeTailnet {
    fn trusted(&self, ip: IpAddr) -> futures::future::BoxFuture<'_, bool> {
        Box::pin(async move { self.0.contains(&ip) })
    }
}

/// Send a hello (with `token`, if any, and `origin` on the upgrade) and return
/// `welcome`, or the `fatal` error text.
async fn hello(addr: SocketAddr, token: Option<&str>, origin: Option<&str>) -> String {
    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    if let Some(o) = origin {
        req.headers_mut().insert("origin", o.parse().unwrap());
    }
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let mut msg = json!({"t": "hello", "protocol": 1, "client": "e2e"});
    if let Some(t) = token {
        msg["token"] = json!(t);
    }
    ws.send(Message::Text(msg.to_string().into())).await.unwrap();
    let Some(Ok(Message::Text(t))) = ws.next().await else { panic!("no reply") };
    let v: Value = serde_json::from_str(&t).unwrap();
    if v["t"] == "welcome" { "welcome".into() } else { v["error"].as_str().unwrap().to_owned() }
}

async fn serve(app: App, tailnet: bool) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    if tailnet {
        let svc = app.tailnet_router().into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(axum::serve(listener, svc).into_future());
    } else {
        tokio::spawn(axum::serve(listener, app.router()).into_future());
    }
    addr
}

#[tokio::test]
async fn tailnet_peers_and_tokens() {
    let tmp = tempfile::tempdir().unwrap();
    let config = Config {
        home: tmp.path().join("home"),
        listen: "127.0.0.1:0".parse().unwrap(),
        listen_tailscale: false,
        tailscale_bin: "false".into(),
        claude_bin: FAKE.into(),
        claude_home: tmp.path().join("claude"),
        idle_timeout: Duration::from_secs(600),
        auto_title: false,
        shell: Some("/bin/sh".into()),
        spawn: Default::default(),
        token: Some("secret".into()),
    };
    std::fs::create_dir_all(&config.home).unwrap();
    let app = App::start(config).await.unwrap();

    let local: IpAddr = "127.0.0.1".parse().unwrap();
    let mut trusting = app.clone();
    trusting.peers = Arc::new(FakeTailnet(vec![local]));
    let mut stranger = app.clone();
    stranger.peers = Arc::new(FakeTailnet(vec![]));

    // Loopback: the token is required, whoever vouches for the peer.
    let loopback = serve(trusting.clone(), false).await;
    assert_eq!(hello(loopback, Some("secret"), None).await, "welcome");
    assert!(hello(loopback, None, None).await.starts_with("unauthorized"));
    assert!(hello(loopback, Some("nope"), None).await.starts_with("unauthorized"));

    // Tailnet, trusted peer: no token needed, but not from a foreign web page.
    let trusted = serve(trusting, true).await;
    assert_eq!(hello(trusted, None, None).await, "welcome");
    assert_eq!(hello(trusted, None, Some("tauri://localhost")).await, "welcome");
    assert!(hello(trusted, None, Some("https://evil.example")).await.starts_with("unauthorized"));
    assert_eq!(hello(trusted, Some("secret"), Some("https://evil.example")).await, "welcome");

    // Tailnet, someone else's device: only the token gets in.
    let untrusted = serve(stranger, true).await;
    let refused = hello(untrusted, None, None).await;
    assert!(refused.starts_with("unauthorized") && refused.contains("Tailscale"), "{refused}");
    assert_eq!(hello(untrusted, Some("secret"), None).await, "welcome");

    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn workspaces_from_other_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "init"]);

    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    c.send(json!({"t": "watch", "id": 2, "view": "sessions", "scope": project})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 2).await;

    // The owner builds: an uncommitted edit in its worktree.
    let owner = c.rpc("session.create", json!({"project": project, "prompt": "build"})).await["id"].clone();
    let row = c.until(|m| session_row_matches(m, |r| r["id"] == owner && r["status"] == "waiting")).await;
    let owner_ws = row["upsert"][0]["workspace"].clone();
    let opath = Path::new(owner_ws["path"].as_str().unwrap()).to_owned();
    std::fs::write(opath.join("a.txt"), "one\nowner edit\n").unwrap();

    // Share it read-only: same directory, started with the edit tools disallowed.
    let reader = c
        .rpc("session.create", json!({"project": project, "prompt": "review", "workspace": "shared", "from": owner}))
        .await["id"]
        .clone();
    let row = c.until(|m| session_row_matches(m, |r| r["id"] == reader && r["status"] == "waiting")).await;
    let rws = row["upsert"][0]["workspace"].clone();
    assert_eq!((rws["mode"].as_str(), rws["path"].as_str()), (Some("shared"), owner_ws["path"].as_str()), "{rws}");
    assert_eq!(rws["from"], owner);
    let started_with = std::fs::read_to_string(git_out_path(&opath, "--git-dir").join("atelier-fake-args")).unwrap();
    assert!(started_with.contains("--disallowedTools Edit,Write,NotebookEdit"), "{started_with}");
    // Sharing a reader resolves to the owner.
    let reader2 = c
        .rpc("session.create", json!({"project": project, "prompt": "again", "workspace": "shared", "from": reader}))
        .await["id"]
        .clone();
    let row = c.until(|m| session_row_matches(m, |r| r["id"] == reader2 && r["status"] == "waiting")).await;
    assert_eq!(row["upsert"][0]["workspace"]["from"], owner);

    // Branch from it: a fresh worktree at a snapshot that includes the owner's uncommitted edit.
    let child = c
        .rpc("session.create", json!({"project": project, "prompt": "alt", "workspace": "worktree", "from": owner}))
        .await["id"]
        .clone();
    let row = c.until(|m| session_row_matches(m, |r| r["id"] == child && r["status"] == "waiting")).await;
    let cws = row["upsert"][0]["workspace"].clone();
    let cpath = Path::new(cws["path"].as_str().unwrap()).to_owned();
    assert_ne!(cpath, opath);
    // The stored first message carries the snapshot note ahead of the prompt. The owner was waiting, not running,
    // so the running note is absent.
    let child_stream = format!("p/{}/s/{}", project.as_str().unwrap(), child.as_str().unwrap());
    c.send(json!({"t": "sub", "id": 9, "filter": {"stream": child_stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live" && m["sub"] == 9).await;
    let first = c
        .seen
        .iter()
        .filter(|m| m["t"] == "events" && m["sub"] == 9)
        .flat_map(kinds_in)
        .find(|(k, _)| k == "user.message")
        .expect("the branch's first message")
        .1["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(first.starts_with("This session's branch starts at a snapshot of its source's working tree"), "{first}");
    assert!(first.ends_with("\n\nalt"), "{first}");
    assert!(!first.contains("mid-edit"), "{first}");
    assert_eq!((cws["mode"].as_str(), cws["from"].clone()), (Some("worktree"), owner.clone()), "{cws}");
    assert!(cws["snapshot"].is_string(), "{cws}");
    assert_eq!(cws["base"], cws["snapshot"]);
    assert_eq!(std::fs::read_to_string(cpath.join("a.txt")).unwrap(), "one\nowner edit\n");
    let ch = c.rpc("session.changes", json!({"session": child})).await;
    assert_eq!(ch["files"], json!([]));
    // The owner is untouched by that.
    assert!(git_out(&opath, &["status", "--porcelain"]).contains("a.txt"));

    // Refusals: no `from` for a share, a directory has nothing to share, and the source must be live.
    let e = rpc_err(&mut c, "session.create", json!({"project": project, "prompt": "x", "workspace": "shared"})).await;
    assert!(e.contains("needs the session"), "{e}");
    let e = rpc_err(
        &mut c,
        "session.create",
        json!({"project": project, "prompt": "x", "workspace": "direct", "from": owner}),
    )
    .await;
    assert!(e.contains("no worktree of its own"), "{e}");

    // Archiving the owner keeps the worktree while a reader is live.
    let r = c.rpc("session.archive", json!({"session": owner})).await;
    assert_eq!(r["removed"], false);
    assert!(r["kept"].as_str().unwrap().contains("is reading this worktree"), "{r}");
    assert!(opath.exists());
    // Nothing else is handed the reader's directory while it's in use.
    let other = c.rpc("session.create", json!({"project": project, "prompt": "other"})).await["id"].clone();
    let row = c.until(|m| session_row_matches(m, |r| r["id"] == other && r["status"] == "waiting")).await;
    assert_ne!(row["upsert"][0]["workspace"]["path"], owner_ws["path"]);

    // Archiving a reader never touches the worktree; the last reader out releases the archived owner's.
    let r = c.rpc("session.archive", json!({"session": reader})).await;
    assert_eq!(r["removed"], false);
    assert!(r["kept"].is_null(), "{r}");
    assert!(opath.exists());
    // Clean first: the owner's uncommitted edit is what would otherwise keep the worktree.
    git(&opath, &["checkout", "-q", "--", "a.txt"]);
    let r = c.rpc("session.archive", json!({"session": reader2})).await;
    assert_eq!(r["removed"], true, "{r}");
    let owner_stream = format!("p/{}/s/{}", project.as_str().unwrap(), owner.as_str().unwrap());
    c.send(json!({"t": "sub", "id": 8, "filter": {"stream": owner_stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live" && m["sub"] == 8).await;
    assert!(c.event_kinds().iter().any(|k| k == "workspace.removed"));

    // A branch's snapshot ref goes with its worktree.
    let snap_ref = format!("refs/atelier/snap/{}", child.as_str().unwrap());
    assert!(!git_out(&repo, &["for-each-ref", &snap_ref]).is_empty());
    let r = c.rpc("session.archive", json!({"session": child})).await;
    assert_eq!(r["removed"], true, "{r}");
    assert!(git_out(&repo, &["for-each-ref", &snap_ref]).is_empty());
    app.supervisor.shutdown().await;
}

async fn boot(tmp: &Path, idle_timeout: Duration) -> (App, std::net::SocketAddr) {
    boot_with(tmp, idle_timeout, false).await
}

async fn boot_with(tmp: &Path, idle_timeout: Duration, auto_title: bool) -> (App, std::net::SocketAddr) {
    let config = Config {
        home: tmp.join("home"),
        listen: "127.0.0.1:0".parse().unwrap(),
        listen_tailscale: false,
        tailscale_bin: "false".into(),
        claude_bin: FAKE.into(),
        claude_home: tmp.join("claude"),
        idle_timeout,
        auto_title,
        shell: Some("/bin/sh".into()),
        spawn: Default::default(),
        token: Some("secret".into()),
    };
    std::fs::create_dir_all(&config.home).unwrap();
    let app = App::start(config).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(axum::serve(listener, app.router()).into_future());
    // Agents started from here on get Atelier's MCP tools, as under `atelierd`.
    app.supervisor.set_mcp_addr(addr);
    (app, addr)
}

async fn rpc_err(c: &mut Client, method: &str, params: Value) -> String {
    let id = 1000 + c.next_id;
    c.send(json!({"t": "rpc", "id": id, "call": {"method": method, "params": params}})).await;
    let reply = c.until(|m| m["id"] == id).await;
    assert_eq!(reply["t"], "error", "{method} should fail: {reply}");
    reply["error"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn worktree_changes_and_archive_cleanup() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "init"]);

    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    c.send(json!({"t": "watch", "id": 2, "view": "sessions", "scope": project})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 2).await;

    // ── dirty case ──
    let dirty = c.rpc("session.create", json!({"project": project, "prompt": "dirty"})).await["id"].clone();
    let row = c.until(|m| session_row_matches(m, |r| r["id"] == dirty && r["status"] == "waiting")).await;
    let ws = row["upsert"][0]["workspace"].clone();
    let (path, branch) =
        (Path::new(ws["path"].as_str().unwrap()).to_owned(), ws["branch"].as_str().unwrap().to_owned());

    let none = c.rpc("session.changes", json!({"session": dirty})).await;
    assert_eq!(none["files"], json!([]));

    std::fs::write(path.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    std::fs::write(path.join("new.txt"), "x\ny\n").unwrap();
    let ch = c.rpc("session.changes", json!({"session": dirty})).await;
    assert_eq!(
        ch["files"],
        json!([
            {"path": "a.txt", "status": "modified", "added": 2, "removed": 1},
            {"path": "new.txt", "status": "untracked", "added": 2, "removed": 0},
        ])
    );
    let patch = c.rpc("session.diff", json!({"session": dirty, "path": "a.txt"})).await["patch"].clone();
    assert!(patch.as_str().unwrap().contains("+TWO"), "{patch}");
    let patch = c.rpc("session.diff", json!({"session": dirty, "path": "new.txt"})).await["patch"].clone();
    assert!(patch.as_str().unwrap().contains("+x"), "{patch}");
    rpc_err(&mut c, "session.diff", json!({"session": dirty, "path": "../repo/a.txt"})).await;

    // Live agent: the project can't be removed.
    let why = rpc_err(&mut c, "project.remove", json!({"project": project})).await;
    assert!(why.contains("running"), "{why}");

    // Uncommitted work: archive keeps everything and says why.
    let r = c.rpc("session.archive", json!({"session": dirty})).await;
    assert_eq!(r["removed"], false);
    assert!(r["kept"].as_str().unwrap().contains("uncommitted"), "{r}");
    assert!(path.exists());

    // ── clean case ──
    let clean = c.rpc("session.create", json!({"project": project, "prompt": "clean"})).await["id"].clone();
    let row = c.until(|m| session_row_matches(m, |r| r["id"] == clean && r["status"] == "waiting")).await;
    let ws = &row["upsert"][0]["workspace"];
    let (cpath, cbranch) =
        (Path::new(ws["path"].as_str().unwrap()).to_owned(), ws["branch"].as_str().unwrap().to_owned());
    let r = c.rpc("session.archive", json!({"session": clean})).await;
    assert_eq!(r["removed"], true, "{r}");
    // The directory is pooled: kept (detached) for the next session, along with its ignored files.
    assert!(cpath.exists());
    assert!(git_out(&cpath, &["branch", "--show-current"]).is_empty());
    std::fs::write(repo.join(".git/info/exclude"), "warm.marker\n").unwrap();
    std::fs::write(cpath.join("warm.marker"), "x").unwrap();
    let branches = std::process::Command::new("git").arg("-C").arg(&repo).args(["branch", "--list"]).output().unwrap();
    let branches = String::from_utf8_lossy(&branches.stdout);
    assert!(!branches.contains(&cbranch) && branches.contains(&branch), "{branches}");

    // A committed, unmerged branch is kept too.
    git(&path, &["add", "."]);
    git(&path, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "work"]);
    let unmerged = c.rpc("session.create", json!({"project": project, "prompt": "unmerged"})).await["id"].clone();
    c.until(|m| session_row_matches(m, |r| r["id"] == unmerged && r["status"] == "waiting")).await;
    let row = c.seen.iter().rev().find(|m| session_row_matches(m, |r| r["id"] == unmerged)).unwrap().clone();
    let upath = Path::new(row["upsert"][0]["workspace"]["path"].as_str().unwrap()).to_owned();
    assert_eq!(upath, cpath, "the pooled worktree is reused");
    assert!(upath.join("warm.marker").exists());
    assert_eq!(
        git_out(&upath, &["branch", "--show-current"]),
        row["upsert"][0]["workspace"]["branch"].as_str().unwrap()
    );
    std::fs::write(upath.join("b.txt"), "b\n").unwrap();
    git(&upath, &["add", "."]);
    git(&upath, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "b"]);
    let r = c.rpc("session.archive", json!({"session": unmerged})).await;
    assert_eq!(r["removed"], false);
    assert!(r["kept"].as_str().unwrap().contains("aren't merged"), "{r}");
    let ch = c.rpc("session.changes", json!({"session": unmerged})).await;
    assert_eq!(ch["files"][0]["path"], "b.txt");

    // The removal is in the log.
    let clean_stream = format!("p/{}/s/{}", project.as_str().unwrap(), clean.as_str().unwrap());
    c.send(json!({"t": "sub", "id": 7, "filter": {"stream": clean_stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live" && m["sub"] == 7).await;
    assert!(c.event_kinds().iter().any(|k| k == "workspace.removed"));
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn import_runs_only_on_request_and_only_adds_what_is_new() {
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let repo = repo.canonicalize().unwrap();
    let cwd = repo.to_str().unwrap();

    let config = Config {
        home: tmp.path().join("home"),
        listen: "127.0.0.1:0".parse().unwrap(),
        listen_tailscale: false,
        tailscale_bin: "false".into(),
        claude_bin: FAKE.into(),
        claude_home: tmp.path().join("claude"),
        idle_timeout: Duration::from_secs(600),
        auto_title: false,
        shell: Some("/bin/sh".into()),
        spawn: Default::default(),
        token: Some("secret".into()),
    };
    // The history already exists when the project is added, as with a real `~/.claude`.
    let slug: String = cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let dir = config.claude_home.join("projects").join(slug);
    std::fs::create_dir_all(&dir).unwrap();
    let theirs = dir.join("native-1.jsonl");
    let line = |ty: &str, ts: &str, content: Value| {
        json!({"type": ty, "cwd": cwd, "timestamp": ts, "message": {"role": ty, "content": content}}).to_string()
    };
    let mut f = std::fs::File::create(&theirs).unwrap();
    writeln!(f, r#"{{"type":"queue-operation","operation":"enqueue"}}"#).unwrap();
    writeln!(f, "{}", line("user", "2026-01-01T00:00:00.000Z", json!("Fix the login bug"))).unwrap();
    writeln!(
        f,
        "{}",
        line(
            "assistant",
            "2026-01-01T00:00:05.000Z",
            json!([{"type": "thinking", "thinking": "", "signature": "SIG"}])
        )
    )
    .unwrap();
    // A session from some other directory is not ours.
    let other = dir.join("native-2.jsonl");
    std::fs::write(
        &other,
        line("user", "2026-01-01T00:00:00.000Z", json!("elsewhere")).replace(cwd, "/elsewhere") + "\n",
    )
    .unwrap();

    std::fs::create_dir_all(&config.home).unwrap();
    let app = App::start(config).await.unwrap();
    let addr = serve(app, false).await;
    let mut c = Client::connect(addr, "secret").await;

    let project = c.rpc("project.add", json!({"path": cwd})).await["id"].clone();
    c.send(json!({"t": "watch", "id": 1, "view": "sessions", "scope": project})).await;
    let snap = c.until(|m| m["t"] == "snapshot" && m["watch"] == 1).await;
    // Adding the project did not import anything.
    assert_eq!(snap["rows"], json!([]));

    let r = c.rpc("project.import", json!({"project": project})).await;
    assert_eq!((r["sessions"].clone(), r["messages"].clone()), (json!(1), json!(2)));
    // The patch may already have arrived while the rpc reply was awaited.
    let is_row =
        |m: &Value| session_row_matches(m, |r| r["imported"] == true && r["updated_at"] == 1_767_225_605_000i64);
    let row = match c.seen.iter().find(|m| is_row(m)) {
        Some(m) => m.clone(),
        None => c.until(is_row).await,
    };
    let row = &row["upsert"][0];
    assert_eq!(row["title"], "Fix the login bug");
    assert_eq!(row["created_at"], 1_767_225_600_000i64);
    assert_eq!(row["workspace"]["path"], cwd);
    let stream = row["stream"].as_str().unwrap().to_owned();

    // Nothing new: nothing imported.
    let r = c.rpc("project.import", json!({"project": project})).await;
    assert_eq!((r["sessions"].clone(), r["messages"].clone()), (json!(0), json!(0)));

    // The terminal session continues, mid-write at the end; only the finished line comes over.
    let mut f = std::fs::OpenOptions::new().append(true).open(&theirs).unwrap();
    writeln!(f, "{}", line("user", "2026-01-01T00:01:00.000Z", json!("and the signup?"))).unwrap();
    write!(f, r#"{{"type":"assistant","#).unwrap();
    let r = c.rpc("project.import", json!({"project": project})).await;
    assert_eq!((r["sessions"].clone(), r["messages"].clone()), (json!(0), json!(1)));
    let r = c.rpc("project.import", json!({"project": project})).await;
    assert_eq!(r["messages"], json!(0));

    c.send(json!({"t": "sub", "id": 2, "filter": {"stream": stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live" && m["sub"] == 2).await;
    let kinds = c.event_kinds();
    assert_eq!(kinds.iter().filter(|k| *k == "session.created").count(), 1);
    assert_eq!(kinds.iter().filter(|k| *k == "cc.user").count(), 2);
    assert_eq!(kinds.iter().filter(|k| *k == "cc.assistant").count(), 1);
    let blob = serde_json::to_string(&c.seen).unwrap();
    assert!(!blob.contains("SIG"), "thinking signatures are stripped");
}

/// One HTTP request over a plain socket: `(status, body)`.
async fn http(addr: SocketAddr, method: &str, path: &str, bearer: Option<&str>, body: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let auth = bearer.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{auth}Content-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    let status = out.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, out.split_once("\r\n\r\n").map(|x| x.1).unwrap_or_default().to_owned())
}

/// The first `cc.user` event in `stream`: what the fake agent printed after calling a tool.
async fn tool_result(c: &mut Client, stream: &str, sub: u64) -> Value {
    c.send(json!({"t": "sub", "id": sub, "filter": {"stream": stream}, "from": 1})).await;
    let frame = c
        .until(|m| {
            m["t"] == "events"
                && m["sub"] == sub
                && m["events"].as_array().unwrap().iter().any(|e| e["kind"] == "cc.user")
        })
        .await;
    let ev = frame["events"].as_array().unwrap().iter().find(|e| e["kind"] == "cc.user").unwrap().clone();
    ev["body"]["message"]["content"][0]["content"].clone()
}

#[tokio::test]
async fn agents_see_other_sessions_through_the_mcp_server() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;

    // A session that knows something.
    let (project, other, _) = session_in_project(&mut c, &repo, "WAL checkpoint notes").await;

    // An agent lists sessions and finds itself marked, next to the other one.
    let me = c.rpc("session.create", json!({"project": project, "prompt": "MCP:sessions:{}"})).await;
    let listing = tool_result(&mut c, me["stream"].as_str().unwrap(), 10).await;
    assert!(listing.get("error").is_none(), "{listing}");
    let text = listing["result"]["content"][0]["text"].as_str().unwrap();
    let mine = text.lines().find(|l| l.starts_with(me["id"].as_str().unwrap())).unwrap_or_else(|| panic!("{text}"));
    assert!(mine.ends_with("(you)"), "{text}");
    assert!(text.contains(&format!("{} · WAL checkpoint notes", other.as_str().unwrap())), "{text}");

    // Another reads that session and gets what was said in it.
    let prompt = format!("MCP:read:{{\"session\":\"{}\"}}", other.as_str().unwrap());
    let reader = c.rpc("session.create", json!({"project": project, "prompt": prompt})).await;
    let read = tool_result(&mut c, reader["stream"].as_str().unwrap(), 11).await;
    let text = read["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("user: WAL checkpoint notes") && text.contains("agent: hi"), "{text}");
    assert!(!text.contains("Bash"), "a permission request isn't conversation: {text}");

    // What the agent was started with: Atelier's server, its tools, and who it is.
    let ws = c.rpc("session.create", json!({"project": project, "prompt": "MCP:sessions:{}"})).await;
    tool_result(&mut c, ws["stream"].as_str().unwrap(), 12).await;
    let wpath = {
        let rows = app.store.read(|c| atelier_server::views::sessions::list(c, None)).await.unwrap();
        rows.into_iter().find(|r| r.id.as_str() == ws["id"].as_str().unwrap()).unwrap().workspace.path
    };
    let args = std::fs::read_to_string(git_out_path(Path::new(&wpath), "--git-dir").join("atelier-fake-args")).unwrap();
    assert!(
        args.contains(
            "--allowedTools mcp__atelier__sessions,mcp__atelier__read,mcp__atelier__send,mcp__atelier__links,mcp__atelier__comments,mcp__atelier__comment,mcp__atelier__resolve"
        ),
        "{args}"
    );
    assert!(args.contains(&format!("--append-system-prompt You are Atelier session {}", ws["id"].as_str().unwrap())));
    let token = args.split("Bearer ").nth(1).unwrap().split('"').next().unwrap().to_owned();

    // The endpoint wants that token: nothing, a wrong one or GET gets no further.
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    assert_eq!(http(addr, "POST", "/mcp", None, ping).await.0, 401);
    assert_eq!(http(addr, "POST", "/mcp", Some("nope"), ping).await.0, 401);
    assert_eq!(http(addr, "GET", "/mcp", Some(&token), "").await.0, 405);
    let (status, body) = http(addr, "POST", "/mcp", Some(&token), ping).await;
    assert_eq!((status, body.contains("\"result\"")), (200, true), "{body}");
    let note = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    assert_eq!(http(addr, "POST", "/mcp", Some(&token), note).await.0, 202);

    // The tailnet listener doesn't serve it at all, even for a valid token.
    let tailnet = serve(app.clone(), true).await;
    assert_eq!(http(tailnet, "POST", "/mcp", Some(&token), ping).await.0, 404);

    // The token dies with its process.
    c.rpc("session.stop", json!({"session": ws["id"]})).await;
    c.until(|m| session_row_matches(m, |r| r["id"] == ws["id"] && r["alive"] == false)).await;
    assert_eq!(http(addr, "POST", "/mcp", Some(&token), ping).await.0, 401);
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn calls_made_by_an_agent_are_attributed_to_it_and_limited() {
    use atelier_core::{Actor, SessionId};
    use atelier_proto::Call;
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let (project, sid, stream) = session_in_project(&mut c, &repo, "hello").await;

    let agent = Actor::Agent(SessionId::from(sid.as_str().unwrap()));
    let rename = Call::SessionRename { session: SessionId::from(sid.as_str().unwrap()), title: "By itself".into() };
    atelier_server::rpc::handle(&app, agent.clone(), Some(7), rename).await.unwrap();
    let st = stream.clone();
    let evs = app.store.events(atelier_core::stream::StreamFilter::Stream(st), 1, 1000).await.unwrap();
    let renamed = evs.iter().find(|e| e.kind == "session.renamed").unwrap();
    assert_eq!((renamed.actor.as_str(), renamed.cause), (format!("agent:{}", sid.as_str().unwrap()).as_str(), Some(7)));

    // People only: removing projects and browsing the server's disk.
    let remove = Call::ProjectRemove { project: project.as_str().unwrap().into() };
    let err = atelier_server::rpc::handle(&app, agent.clone(), None, remove).await.unwrap_err();
    assert!(format!("{err}").contains("only a person"), "{err}");
    let err = atelier_server::rpc::handle(&app, agent, None, Call::FsSuggest {}).await.unwrap_err();
    assert!(format!("{err}").contains("only a person"), "{err}");
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn agents_spawn_child_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "init"]);
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    c.send(json!({"t": "watch", "id": 2, "view": "sessions", "scope": project})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 2).await;

    // The parent has an uncommitted file in its worktree, and holds an MCP token.
    let parent = c.rpc("session.create", json!({"project": project, "prompt": "build"})).await["id"].clone();
    let row = c.until(|m| session_row_matches(m, |r| r["id"] == parent && r["status"] == "waiting")).await;
    let ppath = Path::new(row["upsert"][0]["workspace"]["path"].as_str().unwrap()).to_owned();
    std::fs::write(ppath.join("wip.txt"), "uncommitted\n").unwrap();
    let args = std::fs::read_to_string(git_out_path(&ppath, "--git-dir").join("atelier-fake-args")).unwrap();
    assert!(!args.contains("mcp__atelier__spawn"), "spawn must go through the permission mode: {args}");
    let token = args.split("Bearer ").nth(1).unwrap().split('"').next().unwrap().to_owned();
    let mut n = 0;
    let mut tool = |name: &'static str, a: Value| {
        n += 1;
        let body = json!({"jsonrpc": "2.0", "id": n, "method": "tools/call", "params": {"name": name, "arguments": a}});
        let token = token.clone();
        async move {
            let (status, body) = http(addr, "POST", "/mcp", Some(&token), &body.to_string()).await;
            assert_eq!(status, 200, "{body}");
            let v: Value = serde_json::from_str(&body).unwrap();
            (v["result"]["isError"] == true, v["result"]["content"][0]["text"].as_str().unwrap_or_default().to_owned())
        }
    };

    // Default: a new worktree at a snapshot including the parent's uncommitted file.
    let (is_err, text) = tool("spawn", json!({"task": "try the other way"})).await;
    assert!(!is_err && text.starts_with("started "), "{text}");
    let child = text.split_whitespace().nth(1).unwrap().to_owned();
    let row = c.until(|m| session_row_matches(m, |r| r["id"] == child && r["status"] == "waiting")).await;
    let r = row["upsert"][0].clone();
    assert_eq!(r["parent"], parent);
    let cpath = Path::new(r["workspace"]["path"].as_str().unwrap()).to_owned();
    assert_ne!(cpath, ppath);
    assert_eq!(std::fs::read_to_string(cpath.join("wip.txt")).unwrap(), "uncommitted\n");
    assert_eq!(r["workspace"]["from"], parent);
    // The stream carries `parent` on `session.created`, and the first message the envelope.
    let stream = format!("p/{}/s/{child}", project.as_str().unwrap());
    c.send(json!({"t": "sub", "id": 9, "filter": {"stream": stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live" && m["sub"] == 9).await;
    let evs: Vec<_> = c.seen.iter().filter(|m| m["t"] == "events" && m["sub"] == 9).flat_map(kinds_in).collect();
    let created = &evs.iter().find(|(k, _)| k == "session.created").unwrap().1;
    assert_eq!(created["parent"], parent);
    let first = evs.iter().find(|(k, _)| k == "user.message").unwrap().1["text"].as_str().unwrap().to_owned();
    assert!(first.contains(&format!("started by Atelier session {}", parent.as_str().unwrap())), "{first}");
    assert!(first.contains("a snapshot of session") && first.ends_with("try the other way"), "{first}");

    // Share: the parent's own directory, read-only.
    let (is_err, text) = tool("spawn", json!({"task": "look", "workspace": {"share": "self"}})).await;
    assert!(!is_err && text.contains("read-only"), "{text}");
    let shared = text.split_whitespace().nth(1).unwrap().to_owned();
    let row = c.until(|m| session_row_matches(m, |r| r["id"] == shared && r["status"] == "waiting")).await;
    assert_eq!(row["upsert"][0]["workspace"]["path"].as_str().unwrap(), ppath.to_str().unwrap());
    let started = std::fs::read_to_string(git_out_path(&ppath, "--git-dir").join("atelier-fake-args")).unwrap();
    assert!(started.contains("--disallowedTools Edit,Write,NotebookEdit"), "{started}");

    // `review` is the same, with the review task.
    let (is_err, text) = tool("spawn", json!({"review": "self"})).await;
    assert!(!is_err && text.contains("read-only"), "{text}");

    // Bad parameters are refused before anything starts; so is the 5th live child.
    let (is_err, text) = tool("spawn", json!({"task": "x", "workspace": "elsewhere"})).await;
    assert!(is_err || text.is_empty());
    let (is_err, text) = tool("spawn", json!({"task": "fresh one", "workspace": "fresh"})).await;
    assert!(!is_err, "{text}");
    let (is_err, text) = tool("spawn", json!({"task": "one too many", "workspace": "fresh"})).await;
    assert!(is_err && text.contains("4 children") && text.contains("ATELIER_SPAWN_CHILDREN"), "{text}");
    app.supervisor.shutdown().await;
}

/// A tool call as the agent in `session` would make it: with that session's current MCP token.
async fn call_tool_as(app: &App, addr: SocketAddr, session: &str, name: &str, args: Value) -> (bool, String) {
    let row = app
        .store
        .read({
            let s = session.to_owned();
            move |c| atelier_server::views::sessions::get(c, &s)
        })
        .await
        .unwrap()
        .unwrap();
    let dir = git_out_path(Path::new(&row.workspace.path), "--git-dir");
    let started = std::fs::read_to_string(dir.join("atelier-fake-args")).unwrap();
    let token = started.split("Bearer ").nth(1).unwrap().split('"').next().unwrap().to_owned();
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let (status, body) = http(addr, "POST", "/mcp", Some(&token), &body.to_string()).await;
    assert_eq!(status, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    (v["result"]["isError"] == true, v["result"]["content"][0]["text"].as_str().unwrap_or_default().to_owned())
}

/// Events of one session's stream, once `pred` holds for them (the log is written by other tasks).
async fn events_where(
    app: &App,
    stream: &str,
    pred: impl Fn(&[std::sync::Arc<atelier_core::Event>]) -> bool,
) -> Vec<std::sync::Arc<atelier_core::Event>> {
    for _ in 0..200 {
        let evs =
            app.store.events(atelier_core::stream::StreamFilter::Stream(stream.to_owned()), 1, 10_000).await.unwrap();
        if pred(&evs) {
            return evs;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting on {stream}");
}

fn agent_messages(evs: &[std::sync::Arc<atelier_core::Event>]) -> Vec<&atelier_core::Event> {
    evs.iter().map(|e| &**e).filter(|e| e.kind == "agent.message").collect()
}

async fn repo_with_commit(tmp: &Path) -> PathBuf {
    let repo = tmp.join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);
    repo
}

#[tokio::test]
async fn sessions_message_each_other() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = repo_with_commit(tmp.path()).await;
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let (project, a, a_stream) = session_in_project(&mut c, &repo, "I am A").await;
    let a = a.as_str().unwrap().to_owned();
    let b = c.rpc("session.create", json!({"project": project, "prompt": "I am B"})).await;
    let (b_id, b_stream) = (b["id"].as_str().unwrap().to_owned(), b["stream"].as_str().unwrap().to_owned());
    c.until(|m| session_row_matches(m, |r| r["id"] == b_id.as_str() && r["status"] == "waiting")).await;
    // B is idle, with no process: a message has to wake it.
    c.rpc("session.stop", json!({"session": b_id})).await;
    c.until(|m| session_row_matches(m, |r| r["id"] == b_id.as_str() && r["status"] == "idle" && r["alive"] == false))
        .await;

    // A tells B, by id prefix. The text makes B's fake agent answer with a `send` of its own.
    let reply = format!(r#"MCP:send:{{"to":"{}","text":"pong"}}"#, a);
    // Ids made together share their first characters (they start with a timestamp): a prefix has to go past them.
    let (is_err, text) = call_tool_as(&app, addr, &a, "send", json!({"to": &b_id[..14], "text": reply})).await;
    assert!(!is_err, "{text}");
    assert_eq!(text, format!("delivered to {b_id} (idle — woke it)"));

    // B's stream: an agent.message authored by A, caused by A's latest assistant event, then a turn.
    let evs =
        events_where(&app, &b_stream, |e| !agent_messages(e).is_empty() && e.iter().any(|x| x.kind == "turn.ended"))
            .await;
    let msg = agent_messages(&evs)[0];
    assert_eq!(msg.actor, format!("agent:{a}"));
    let a_events = events_where(&app, &a_stream, |_| true).await;
    let last_assistant = a_events.iter().filter(|e| e.kind == "cc.assistant").map(|e| e.seq).max();
    assert!(last_assistant.is_some());
    assert_eq!(msg.cause, last_assistant);
    let body: Value = serde_json::from_str(msg.body.get()).unwrap();
    assert_eq!(
        (body["from"].as_str(), body["mode"].as_str(), body["hops"].as_u64()),
        (Some(a.as_str()), Some("tell"), Some(1))
    );
    assert!(
        body["text"].as_str().unwrap().starts_with("MCP:send:"),
        "the log keeps the sender's words, not the envelope"
    );

    // The agent was handed the envelope.
    let started = events_where(&app, &b_stream, |e| e.iter().any(|x| x.kind == "cc.user")).await;
    assert!(started.iter().any(|e| e.kind == "process.started"));

    // B's reply reaches A as an agent.message from B, one hop further.
    let evs = events_where(&app, &a_stream, |e| !agent_messages(e).is_empty()).await;
    let back = agent_messages(&evs)[0];
    assert_eq!(back.actor, format!("agent:{b_id}"));
    let body: Value = serde_json::from_str(back.body.get()).unwrap();
    assert_eq!((body["text"].as_str(), body["hops"].as_u64()), (Some("pong"), Some(2)));
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn send_refusals() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = repo_with_commit(tmp.path()).await;
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let (project, a, _) = session_in_project(&mut c, &repo, "A").await;
    let a = a.as_str().unwrap().to_owned();
    let b =
        c.rpc("session.create", json!({"project": project, "prompt": "B"})).await["id"].as_str().unwrap().to_owned();
    c.until(|m| session_row_matches(m, |r| r["id"] == b.as_str() && r["status"] == "waiting")).await;
    let refused = |(is_err, text): (bool, String)| {
        assert!(is_err, "{text}");
        text
    };

    let t = refused(call_tool_as(&app, addr, &a, "send", json!({"to": &a, "text": "hi"})).await);
    assert!(t.contains("yourself"), "{t}");
    let t = refused(call_tool_as(&app, addr, &a, "send", json!({"to": &b, "text": "  "})).await);
    assert!(t.contains("empty"), "{t}");
    let t = refused(call_tool_as(&app, addr, &a, "send", json!({"to": &b, "text": "x".repeat(16 * 1024 + 1)})).await);
    assert!(t.contains("limit"), "{t}");
    let t = refused(call_tool_as(&app, addr, &a, "send", json!({"to": "01", "text": "hi"})).await);
    assert!(t.contains("too short"), "{t}");
    // Session ids made at the same moment share a long prefix: it names both.
    let common = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    if common >= 4 {
        let t = refused(call_tool_as(&app, addr, &a, "send", json!({"to": &a[..common], "text": "hi"})).await);
        assert!(t.contains("matches 2 sessions") && t.contains(&a) && t.contains(&b), "{t}");
    }
    c.rpc("session.archive", json!({"session": b})).await;
    c.until(|m| session_row_matches(m, |r| r["id"] == b.as_str() && r["archived"] == true)).await;
    let t = refused(call_tool_as(&app, addr, &a, "send", json!({"to": &b, "text": "hi"})).await);
    assert!(t.contains("archived"), "{t}");
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn hops_stop_ping_pong_and_a_person_resets_them() {
    use atelier_core::{Actor, SessionId};
    use atelier_proto::Call;
    let tmp = tempfile::tempdir().unwrap();
    let repo = repo_with_commit(tmp.path()).await;
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let (project, a, a_stream) = session_in_project(&mut c, &repo, "A").await;
    let a = a.as_str().unwrap().to_owned();
    let b =
        c.rpc("session.create", json!({"project": project, "prompt": "B"})).await["id"].as_str().unwrap().to_owned();
    c.until(|m| session_row_matches(m, |r| r["id"] == b.as_str() && r["status"] == "waiting")).await;

    let send = |from: &str, to: &str| {
        let call = Call::SessionSend {
            session: SessionId::from(to),
            text: "again".into(),
            refs: vec![],
            images: vec![],
            settings: None,
        };
        let (app, from) = (app.clone(), SessionId::from(from));
        async move { atelier_server::rpc::handle(&app, Actor::Agent(from), None, call).await }
    };
    // Each message counts from the one the sender last received: 1, 2, … 6 go through, the 7th doesn't.
    for hop in 1..=6 {
        let (from, to) = if hop % 2 == 1 { (&a, &b) } else { (&b, &a) };
        send(from, to).await.unwrap_or_else(|e| panic!("hop {hop}: {e:#}"));
    }
    let err = send(&a, &b).await.unwrap_err();
    assert!(format!("{err}").contains("hop limit reached"), "{err}");

    // The person speaks to A: its next message is hop 1 again.
    c.rpc("session.send", json!({"session": a, "text": "carry on"})).await;
    events_where(&app, &a_stream, |e| e.iter().any(|x| x.kind == "user.message" && x.actor == "user")).await;
    send(&a, &b).await.unwrap();
    let b_stream = format!("p/{}/s/{b}", project.as_str().unwrap());
    let evs = events_where(&app, &b_stream, |e| agent_messages(e).len() == 4).await;
    let hops: Vec<u64> = agent_messages(&evs)
        .iter()
        .map(|e| serde_json::from_str::<Value>(e.body.get()).unwrap()["hops"].as_u64().unwrap())
        .collect();
    assert_eq!(hops, [1, 3, 5, 1]);
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn a_message_to_a_busy_session_waits_for_its_turn() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = repo_with_commit(tmp.path()).await;
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let (project, a, _) = session_in_project(&mut c, &repo, "A").await;
    let a = a.as_str().unwrap().to_owned();
    // B is mid-turn: its fake agent is waiting for a permission answer.
    let b = c.rpc("session.create", json!({"project": project, "prompt": "B"})).await;
    let (b_id, b_stream) = (b["id"].as_str().unwrap().to_owned(), b["stream"].as_str().unwrap().to_owned());
    c.until(|m| session_row_matches(m, |r| r["id"] == b_id.as_str() && r["status"] == "waiting")).await;

    let (is_err, text) = call_tool_as(&app, addr, &a, "send", json!({"to": &b_id, "text": "when you can"})).await;
    assert!(!is_err, "{text}");
    assert_eq!(text, format!("delivered to {b_id} (running — it will see this after its current turn)"));
    // Logged at once, but held back: B hasn't started another turn, so it has said "hi" once.
    let evs = events_where(&app, &b_stream, |e| !agent_messages(e).is_empty()).await;
    assert_eq!(evs.iter().filter(|e| e.kind == "cc.assistant").count(), 1);
    assert!(!evs.iter().any(|e| e.kind == "turn.ended"));
    // The person's answer ends the turn; then the queued message runs as the next one.
    c.rpc("session.answer", json!({"session": b_id, "request_id": "r1", "decision": {"behavior": "allow"}})).await;
    let evs = events_where(&app, &b_stream, |e| e.iter().filter(|x| x.kind == "cc.assistant").count() == 2).await;
    let kinds: Vec<_> = evs
        .iter()
        .map(|e| e.kind.as_str())
        .filter(|k| ["agent.message", "turn.ended", "cc.assistant"].contains(k))
        .collect();
    assert_eq!(kinds, ["cc.assistant", "agent.message", "turn.ended", "cc.assistant"]);
    app.supervisor.shutdown().await;
}

fn file_events(c: &Client) -> Vec<Value> {
    c.seen
        .iter()
        .filter(|m| m["t"] == "events")
        .flat_map(|m| m["events"].as_array().unwrap().clone())
        .filter(|e| e["kind"] == "file.changed")
        .collect()
}

/// Read frames until the sub has seen at least `n` file events, then return them all.
async fn file_events_reaching(c: &mut Client, n: usize) -> Vec<Value> {
    while file_events(c).len() < n {
        c.until(|m| m["t"] == "events").await;
    }
    file_events(c)
}

/// Nothing more arrives for a while (the watcher debounces at 100 ms).
async fn settle(c: &mut Client) {
    while tokio::time::timeout(Duration::from_millis(700), c.until(|m| m["t"] == "events")).await.is_ok() {}
}

#[tokio::test]
async fn atelier_files_become_events() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let tickets = repo.join(".atelier/tickets");
    std::fs::create_dir_all(&tickets).unwrap();
    let ticket = tickets.join("X.md");
    std::fs::write(&ticket, "one").unwrap();
    std::fs::write(tickets.join(".hidden"), "skip me").unwrap();

    let config = Config {
        home: tmp.path().join("home"),
        listen: "127.0.0.1:0".parse().unwrap(),
        listen_tailscale: false,
        tailscale_bin: "false".into(),
        claude_bin: FAKE.into(),
        claude_home: tmp.path().join("claude"),
        idle_timeout: Duration::from_secs(600),
        auto_title: false,
        shell: Some("/bin/sh".into()),
        spawn: Default::default(),
        token: Some("secret".into()),
    };
    std::fs::create_dir_all(&config.home).unwrap();
    let serve = |app: &App| {
        let app = app.clone();
        async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(axum::serve(listener, app.router()).into_future());
            addr
        }
    };

    let app = App::start(config.clone()).await.unwrap();
    let mut c = Client::connect(serve(&app).await, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    let stream = format!("p/{}", project.as_str().unwrap());
    c.send(json!({"t": "sub", "id": 1, "filter": {"stream": stream}, "from": 1})).await;

    // Added: the existing file arrives with its text; the hidden one doesn't.
    let evs = file_events_reaching(&mut c, 1).await;
    assert_eq!(
        (evs[0]["body"]["path"].as_str(), evs[0]["body"]["text"].as_str()),
        (Some(".atelier/tickets/X.md"), Some("one"))
    );
    assert_eq!(evs[0]["actor"], "atelier");

    // Edited: exactly one more event.
    std::fs::write(&ticket, "two").unwrap();
    let evs = file_events_reaching(&mut c, 2).await;
    settle(&mut c).await;
    assert_eq!(file_events(&c).len(), 2);
    assert_eq!(evs[1]["body"]["text"], "two");

    // A burst of writes coalesces; the last event has the final content.
    for i in 0..20 {
        std::fs::write(&ticket, format!("burst {i}")).unwrap();
    }
    file_events_reaching(&mut c, 3).await;
    settle(&mut c).await;
    let evs = file_events(&c);
    assert!(evs.len() <= 8, "{} events for one burst", evs.len());
    assert_eq!(evs.last().unwrap()["body"]["text"], "burst 19");

    // A new file in a new directory (as `git pull` would bring).
    let n = evs.len();
    std::fs::create_dir_all(repo.join(".atelier/notes")).unwrap();
    std::fs::write(repo.join(".atelier/notes/n.md"), "note").unwrap();
    let evs = file_events_reaching(&mut c, n + 1).await;
    assert_eq!(evs.last().unwrap()["body"]["path"], ".atelier/notes/n.md");

    // Deleted: text is null.
    std::fs::remove_file(&ticket).unwrap();
    let evs = file_events_reaching(&mut c, n + 2).await;
    assert_eq!(evs.last().unwrap()["body"], json!({"path": ".atelier/tickets/X.md", "text": null}));
    settle(&mut c).await;
    let total = file_events(&c).len();

    // Restart with nothing changed: no new events.
    let _ = app.stopping.send(true);
    drop(c);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let app = App::start(config.clone()).await.unwrap();
    let mut c = Client::connect(serve(&app).await, "secret").await;
    c.send(json!({"t": "sub", "id": 1, "filter": {"stream": stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live").await;
    assert_eq!(file_events(&c).len(), total);

    // Edit while stopped: the restart appends exactly one event.
    let _ = app.stopping.send(true);
    drop(c);
    tokio::time::sleep(Duration::from_millis(200)).await;
    std::fs::write(repo.join(".atelier/notes/n.md"), "note, edited").unwrap();
    let app = App::start(config).await.unwrap();
    let mut c = Client::connect(serve(&app).await, "secret").await;
    c.send(json!({"t": "sub", "id": 1, "filter": {"stream": stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live").await;
    assert_eq!(file_events(&c).len(), total + 1);
    assert_eq!(file_events(&c).last().unwrap()["body"]["text"], "note, edited");
}

#[tokio::test]
async fn tickets_view_follows_files_on_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let tickets = repo.join(".atelier/tickets");
    std::fs::create_dir_all(&tickets).unwrap();
    let ticket = tickets.join("AT-1.md");
    let text = |status: &str| format!("---\nid: AT-1\ntitle: \"One: `x`\"\nstatus: {status}\n---\n- [ ] a\n");
    std::fs::write(&ticket, text("open")).unwrap();
    std::fs::write(tickets.join("README.md"), "# Tickets").unwrap();

    let config = Config {
        home: tmp.path().join("home"),
        listen: "127.0.0.1:0".parse().unwrap(),
        listen_tailscale: false,
        tailscale_bin: "false".into(),
        claude_bin: FAKE.into(),
        claude_home: tmp.path().join("claude"),
        idle_timeout: Duration::from_secs(600),
        auto_title: false,
        shell: Some("/bin/sh".into()),
        spawn: Default::default(),
        token: Some("secret".into()),
    };
    std::fs::create_dir_all(&config.home).unwrap();
    let app = App::start(config).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(axum::serve(listener, app.router()).into_future());
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();

    c.send(json!({"t": "watch", "id": 2, "view": "tickets", "scope": project})).await;
    // The initial scan may land before or after the snapshot; either way the row shows up.
    let has_row = |m: &Value, status: &str| {
        m["watch"] == 2
            && ["rows", "upsert"].iter().any(|k| {
                m[k].as_array().is_some_and(|rs| rs.iter().any(|r| r["id"] == "AT-1" && r["status"] == status))
            })
    };
    let m = c.until(|m| has_row(m, "open")).await;
    let row = m["rows"].as_array().or(m["upsert"].as_array()).unwrap().iter().find(|r| r["id"] == "AT-1").unwrap();
    assert_eq!((row["title"].as_str(), row["checks_total"].as_u64()), (Some("One: `x`"), Some(1)));
    assert!(!c.seen.iter().any(|m| m["watch"] == 2 && m.to_string().contains("README")));

    std::fs::write(&ticket, text("in progress")).unwrap();
    c.until(|m| has_row(m, "in progress")).await;
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn board_config_is_watched_from_its_file() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(repo.join(".atelier")).unwrap();
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    let project = project.as_str().unwrap();

    // No file: the defaults, one row for the project.
    c.send(json!({"t": "watch", "id": 2, "view": "board", "scope": project})).await;
    let snap = c.until(|m| m["t"] == "snapshot" && m["watch"] == 2).await;
    let rows = snap["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["from_file"], false);
    assert_eq!(rows[0]["config"]["statuses"], json!(["open", "in-progress", "done"]));
    assert_eq!(rows[0]["config"]["columns"].as_array().unwrap().len(), 3);

    // Written: a patch with the new columns.
    let text = r#"{"statuses": ["open", "review"], "columns": [
        {"title": "To do", "statuses": ["open"]}, {"title": "Review", "statuses": ["review"], "collapsed": true}]}"#;
    std::fs::write(repo.join(".atelier/board.json"), text).unwrap();
    let patch = c.until(|m| m["t"] == "patch" && m["watch"] == 2).await;
    let row = &patch["upsert"][0];
    assert_eq!((row["id"].as_str(), row["from_file"].as_bool()), (Some(project), Some(true)));
    assert_eq!(row["config"]["columns"][1]["title"], "Review");
    assert_eq!(row["config"]["columns"][1]["collapsed"], true);
    assert_eq!(row["problems"], json!([]));

    // Deleted: back to the defaults.
    std::fs::remove_file(repo.join(".atelier/board.json")).unwrap();
    let patch = c.until(|m| m["t"] == "patch" && m["watch"] == 2 && m["upsert"][0]["from_file"] == false).await;
    assert_eq!(patch["upsert"][0]["config"]["statuses"], json!(["open", "in-progress", "done"]));
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn ticket_update_writes_the_file_and_refuses_a_stale_expect() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let tickets = repo.join(".atelier/tickets");
    std::fs::create_dir_all(&tickets).unwrap();
    let ticket = tickets.join("AT-1.md");
    let open = "---\nid: AT-1\ntitle: \"One\"\nstatus: open\n---\n- [ ] a\n";
    let review = open.replace("status: open", "status: review");
    std::fs::write(&ticket, open).unwrap();

    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    let pid = project.as_str().unwrap().to_owned();
    c.send(json!({"t": "watch", "id": 2, "view": "tickets", "scope": project})).await;
    c.until(|m| m["watch"] == 2 && m.to_string().contains("AT-1")).await;

    let r =
        c.rpc("ticket.update", json!({"project": pid, "ticket": "AT-1", "status": "review", "expect": "open"})).await;
    assert_eq!(r, Value::Null);
    assert_eq!(std::fs::read_to_string(&ticket).unwrap(), review);
    c.until(|m| m["watch"] == 2 && m.to_string().contains("\"review\"")).await;

    // Someone (an editor, an agent) moved it on since the client looked: refused, file untouched.
    let err =
        rpc_err(&mut c, "ticket.update", json!({"project": pid, "ticket": "AT-1", "status": "done", "expect": "open"}))
            .await;
    assert!(err.contains("AT-1 is now *review* (changed elsewhere)"), "{err}");
    assert_eq!(std::fs::read_to_string(&ticket).unwrap(), review);

    // One event for the write, attributed to the person; the watcher's notification adds nothing.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let evs = events_where(&app, &format!("p/{pid}"), |_| true).await;
    let changed: Vec<_> = evs.iter().filter(|e| e.kind == "file.changed").collect();
    assert_eq!(changed.len(), 2, "{changed:?}");
    assert_eq!(changed.iter().filter(|e| e.actor == "user").count(), 1);
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn board_update_writes_the_file_and_refuses_problems() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    let pid = project.as_str().unwrap().to_owned();
    c.send(json!({"t": "watch", "id": 2, "view": "board", "scope": project})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 2).await;

    let config = json!({"statuses": ["open", "done"], "columns": [
        {"title": "To do", "statuses": ["open"]}, {"title": "Done", "statuses": ["done"], "collapsed": true}]});
    let r = c.rpc("board.update", json!({"project": pid, "config": config})).await;
    assert_eq!(r, Value::Null);
    let patch = c.until(|m| m["t"] == "patch" && m["watch"] == 2 && m["upsert"][0]["from_file"] == true).await;
    assert_eq!(patch["upsert"][0]["config"]["columns"][1]["collapsed"], true);
    assert_eq!(patch["upsert"][0]["problems"], json!([]));

    // A column with no statuses: refused, and the file keeps what it had.
    let bad = json!({"statuses": ["open"], "columns": [{"title": "Empty", "statuses": []}]});
    let err = rpc_err(&mut c, "board.update", json!({"project": pid, "config": bad})).await;
    assert!(err.contains("column `Empty` has no statuses; dropped"), "{err}");
    let on_disk: Value =
        serde_json::from_str(&std::fs::read_to_string(repo.join(".atelier/board.json")).unwrap()).unwrap();
    assert_eq!(on_disk["statuses"], json!(["open", "done"]));

    // A key this server doesn't know, written by a newer client, survives an older client's update.
    let newer = json!({"statuses": ["open", "done"], "theme": "dark", "columns": [
        {"title": "To do", "statuses": ["open"], "colour": "gold"}, {"title": "Done", "statuses": ["done"]}]});
    std::fs::write(repo.join(".atelier/board.json"), newer.to_string()).unwrap();
    let plain = json!({"statuses": ["open", "done"], "columns": [
        {"title": "To do", "statuses": ["open"], "collapsed": true}, {"title": "Done", "statuses": ["done"]}]});
    c.rpc("board.update", json!({"project": pid, "config": plain})).await;
    let on_disk: Value =
        serde_json::from_str(&std::fs::read_to_string(repo.join(".atelier/board.json")).unwrap()).unwrap();
    assert_eq!(on_disk["theme"], "dark");
    assert_eq!(on_disk["columns"][0]["colour"], "gold");
    assert_eq!(on_disk["columns"][0]["collapsed"], true);
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn doc_view_and_file_write_compare_and_swap() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(repo.join(".atelier/tickets")).unwrap();
    let ticket = repo.join(".atelier/tickets/AT-1.md");
    let v1 = "---\nid: AT-1\nstatus: open\n---\n- [ ] a\n";
    std::fs::write(&ticket, v1).unwrap();

    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    let pid = project.as_str().unwrap().to_owned();
    let path = ".atelier/tickets/AT-1.md";
    let key = format!("{pid}/{path}");

    // Rows arrive as the snapshot's or a patch's; find the doc row with this text in either.
    let has = |m: &Value, text: &str| {
        m["watch"] == 2
            && ["rows", "upsert"].iter().any(|k| m[k].as_array().is_some_and(|rs| rs.iter().any(|r| r["text"] == text)))
    };
    let row_of = |m: &Value| {
        m["rows"].as_array().or(m["upsert"].as_array()).unwrap().iter().find(|r| r["key"] == key).unwrap().clone()
    };
    c.send(json!({"t": "watch", "id": 2, "view": "doc", "scope": key})).await;
    let r1 = row_of(&c.until(|m| has(m, v1)).await);
    assert_eq!(r1["hash"].as_str().unwrap().len(), 16);
    assert_eq!((r1["path"].as_str(), r1["actor"].as_str()), (Some(path), Some("atelier")));

    // The right base writes, as the caller, and the patch carries the new text and hash.
    let v2 = v1.replace("- [ ]", "- [x]");
    let w = |text: &str, base: Value| json!({"project": pid, "path": path, "text": text, "base": base});
    assert_eq!(c.rpc("file.write", w(&v2, r1["hash"].clone())).await, Value::Null);
    assert_eq!(std::fs::read_to_string(&ticket).unwrap(), v2);
    let r2 = row_of(&c.until(|m| has(m, &v2)).await);
    assert_ne!(r2["hash"], r1["hash"]);
    assert_eq!(r2["actor"], "user");

    // A stale base is refused with the current hash, and nothing is written.
    let err = rpc_err(&mut c, "file.write", w("nope", r1["hash"].clone())).await;
    assert_eq!(err, format!("stale: {}", r2["hash"].as_str().unwrap()), "{err}");
    assert_eq!(std::fs::read_to_string(&ticket).unwrap(), v2);

    // An edit on disk the watcher hasn't ingested yet still counts: the check reads the disk.
    let v3 = format!("{v2}- [ ] b\n");
    std::fs::write(&ticket, &v3).unwrap();
    let err = rpc_err(&mut c, "file.write", w("nope", r2["hash"].clone())).await;
    assert!(err.starts_with("stale: "), "{err}");
    // ...and it reaches the watch.
    c.until(|m| has(m, &v3)).await;

    // `base: null` creates, and refuses an existing file.
    let err = rpc_err(&mut c, "file.write", w("x", Value::Null)).await;
    assert!(err.contains("already exists"), "{err}");
    let new = json!({"project": pid, "path": ".atelier/notes/n.md", "text": "hi", "base": null});
    assert_eq!(c.rpc("file.write", new).await, Value::Null);
    assert_eq!(std::fs::read_to_string(repo.join(".atelier/notes/n.md")).unwrap(), "hi");

    // Only mirrored paths under `.atelier/`.
    for bad in ["README.md", ".atelier/../x.md", ".atelier/.hidden", ".atelier/a.tmp"] {
        let p = json!({"project": pid, "path": bad, "text": "x", "base": null});
        let err = rpc_err(&mut c, "file.write", p).await;
        assert!(err.contains("isn't a file Atelier keeps") || err.contains("not under"), "{bad}: {err}");
        assert!(!repo.join(bad).exists(), "{bad}");
    }

    // A deleted file leaves the view.
    std::fs::remove_file(&ticket).unwrap();
    c.until(|m| m["watch"] == 2 && m["remove"].as_array().is_some_and(|r| r.iter().any(|k| *k == key))).await;
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn file_read_stays_inside_the_root() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::write(repo.join("docs/a.md"), "# A\n").unwrap();
    std::fs::create_dir_all(repo.join("crates/x/deep")).unwrap();
    std::fs::write(repo.join("crates/x/deep/n.md"), "# N\n").unwrap();
    std::fs::create_dir_all(repo.join("node_modules/p")).unwrap();
    std::fs::write(repo.join("node_modules/p/README.md"), "# P\n").unwrap();
    std::fs::write(repo.join("bin.dat"), b"a\0b").unwrap();
    std::fs::write(repo.join("big.md"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
    let secret = tmp.path().join("secret.md");
    std::fs::write(&secret, "secret").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&secret, repo.join("link.md")).unwrap();
        std::os::unix::fs::symlink(tmp.path(), repo.join("up")).unwrap();
        // A link that stays inside is fine.
        std::os::unix::fs::symlink(repo.join("docs/a.md"), repo.join("inside.md")).unwrap();
    }

    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let pid = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].as_str().unwrap().to_owned();
    let read = |path: &str| json!({"project": pid, "path": path});

    let ok = c.rpc("file.read", read("docs/a.md")).await;
    assert_eq!(ok["text"], "# A\n");
    assert_eq!(ok["hash"].as_str().unwrap().len(), 16);
    #[cfg(unix)]
    assert_eq!(c.rpc("file.read", read("inside.md")).await["text"], "# A\n");

    let outside = secret.to_str().unwrap().to_owned();
    for bad in ["../secret.md", "docs/../../secret.md", outside.as_str(), "/etc/passwd", "link.md", "up/secret.md", ""]
    {
        let err = rpc_err(&mut c, "file.read", read(bad)).await;
        assert!(
            !err.contains("secret") || err.contains("isn't inside") || err.contains("isn't a path"),
            "{bad}: {err}"
        );
        assert!(
            err.contains("isn't inside the project") || err.contains("isn't a path") || err.contains("no file"),
            "{bad}: {err}"
        );
    }
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".env"), "KEY=1").unwrap();
    std::fs::write(repo.join(".git/config"), "[core]").unwrap();
    std::fs::create_dir_all(repo.join(".atelier/notes")).unwrap();
    std::fs::write(repo.join(".atelier/notes/n.md"), "n").unwrap();
    std::fs::write(repo.join(".atelier/.hidden"), "h").unwrap();
    for bad in [".env", ".git/config", "docs/.x.md", ".atelier/.hidden", "./.env"] {
        let err = rpc_err(&mut c, "file.read", read(bad)).await;
        assert!(err.contains("isn't a document") || err.contains("isn't a path"), "{bad}: {err}");
    }
    assert_eq!(c.rpc("file.read", read(".atelier/notes/n.md")).await["text"], "n");
    let list = c.rpc("file.list", json!({"project": pid})).await;
    assert_eq!(list["paths"], json!(["big.md", "crates/x/deep/n.md", "docs/a.md", "inside.md", "link.md"]));
    let all = c.rpc("file.list", json!({"project": pid, "all": true})).await;
    assert_eq!(
        all["paths"],
        json!([".atelier/notes/n.md", "big.md", "bin.dat", "crates/x/deep/n.md", "docs/a.md", "inside.md", "link.md"])
    );
    assert_eq!(all["truncated"], false);
    assert!(rpc_err(&mut c, "file.read", read("bin.dat")).await.contains("isn't a text file"));
    assert!(rpc_err(&mut c, "file.read", read("big.md")).await.contains("over 1024 KB"));

    // In a git work tree the listing follows git's ignore rules instead of a fixed skip list.
    std::fs::remove_dir_all(repo.join(".git")).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join(".gitignore"), "big.md\nbin.dat\n").unwrap();
    let list = c.rpc("file.list", json!({"project": pid})).await;
    assert_eq!(
        list["paths"],
        json!(["crates/x/deep/n.md", "docs/a.md", "inside.md", "link.md", "node_modules/p/README.md"])
    );
    let all = c.rpc("file.list", json!({"project": pid, "all": true})).await;
    assert!(all["paths"].as_array().unwrap().iter().any(|p| p == ".atelier/notes/n.md"));
    assert!(!all["paths"].as_array().unwrap().iter().any(|p| p == "bin.dat" || p == ".gitignore" || p == ".env"));
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn search_finds_a_session_by_its_reply() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);

    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    // Waiting on the permission request means the reply ("hi") is already in the log.
    let (project, sid, _) = session_in_project(&mut c, &repo, "Tidy the parser").await;

    let hits = c.rpc("search.query", json!({"q": "hi"})).await;
    let hit = &hits.as_array().unwrap()[0];
    assert_eq!((&hit["session"], &hit["project"], &hit["role"]), (&sid, &project, &json!("agent")));
    assert_eq!(hit["snippet"], "\u{2}hi\u{3}");
    assert_eq!(hit["title"], "Tidy the parser");

    let scoped = c.rpc("search.query", json!({"q": "pars", "project": project, "limit": 5})).await;
    assert_eq!(scoped[0]["session"], sid);
    assert_eq!(c.rpc("search.query", json!({"q": "pars", "project": "elsewhere"})).await, json!([]));
    assert_eq!(c.rpc("search.query", json!({"q": "  "})).await, json!([]));
    app.supervisor.shutdown().await;
}

impl Client {
    /// Read until terminal `term`'s output (binary frames) contains `needle`; returns all of it. Text frames go to
    /// `seen` as usual.
    async fn term_until(&mut self, term: u32, needle: &str) -> String {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut out = Vec::new();
        loop {
            let frame = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {needle:?}; got {:?}", String::from_utf8_lossy(&out)))
                .unwrap()
                .unwrap();
            match frame {
                Message::Binary(b) => {
                    assert_eq!(u32::from_be_bytes(b[..4].try_into().unwrap()), term);
                    out.extend_from_slice(&b[4..]);
                    if String::from_utf8_lossy(&out).contains(needle) {
                        return String::from_utf8_lossy(&out).into_owned();
                    }
                }
                Message::Text(t) => self.seen.push(serde_json::from_str(&t).unwrap()),
                _ => {}
            }
        }
    }

    /// Output bytes received within `wait`.
    async fn term_drain(&mut self, wait: Duration) -> usize {
        let mut n = 0;
        while let Ok(Some(Ok(frame))) = tokio::time::timeout(wait, self.ws.next()).await {
            if let Message::Binary(b) = frame {
                n += b.len() - 4;
            }
        }
        n
    }
}

#[tokio::test]
async fn terminals_run_a_shell_stream_with_credit_and_end() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let (_app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    c.send(json!({"t": "watch", "id": 9, "view": "terminals"})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 9 && m["rows"] == json!([])).await;

    let term = c.rpc("terminal.open", json!({"project": project, "cols": 80, "rows": 24})).await["id"].as_u64().unwrap()
        as u32;
    let row = c.until(|m| m["t"] == "snapshot" && m["watch"] == 9 && m["rows"][0]["id"] == term).await;
    assert_eq!(row["rows"][0]["title"], "sh");
    assert_eq!(row["rows"][0]["busy"], false);

    // Attaching sets the size and starts with a replay marker.
    c.send(json!({"t": "term_attach", "term": term, "cols": 100, "rows": 30})).await;
    c.send(json!({"t": "term_input", "term": term, "data": "echo $((6*7)); stty size; pwd\r"})).await;
    let out = c.term_until(term, "30 100").await;
    assert!(out.contains("42"), "{out}");
    let out = c.term_until(term, "repo").await;
    assert!(out.contains("repo"), "{out}");
    assert!(c.seen.iter().any(|m| m["t"] == "term_replay" && m["term"] == term));

    // A flood stops at the window until the client acknowledges what it has drawn.
    c.send(
        json!({"t": "term_input", "term": term, "data": "head -c 3000000 /dev/zero | tr '\\\\0' x; echo; echo DONE\r"}),
    )
    .await;
    let first = c.term_drain(Duration::from_millis(700)).await;
    assert!(first > 0 && first <= 512 * 1024 + 4096, "sent {first} bytes without acks");
    c.send(json!({"t": "term_ack", "term": term, "bytes": 1u64 << 40})).await;
    c.term_until(term, "DONE").await;

    // Another client attaching later is replayed what the server still holds.
    let mut d = Client::connect(addr, "secret").await;
    d.send(json!({"t": "term_attach", "term": term, "cols": 100, "rows": 30})).await;
    d.term_until(term, "DONE").await;

    // The shell exiting ends the terminal for everyone attached, and the list.
    let mark = c.seen.len();
    c.send(json!({"t": "term_input", "term": term, "data": "exit 3\r"})).await;
    let exit = c.until(|m| m["t"] == "term_exit" && m["term"] == term).await;
    assert_eq!(exit["code"], 3);
    d.until(|m| m["t"] == "term_exit" && m["term"] == term).await;
    c.until_after(mark, |m| m["t"] == "snapshot" && m["watch"] == 9 && m["rows"] == json!([])).await;

    // Attaching to a terminal that's gone says so at once.
    let mark = c.seen.len();
    c.send(json!({"t": "term_attach", "term": term, "cols": 80, "rows": 24})).await;
    c.until_after(mark, |m| m["t"] == "term_exit" && m["term"] == term).await;

    // terminal.close hangs up a shell, whatever it's doing.
    let t2 = c.rpc("terminal.open", json!({"project": project, "cols": 80, "rows": 24})).await["id"].as_u64().unwrap();
    c.send(json!({"t": "term_attach", "term": t2, "cols": 80, "rows": 24})).await;
    c.send(json!({"t": "term_input", "term": t2, "data": "sleep 30\r"})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 9 && m["rows"][0]["busy"] == true).await;
    let mark = c.seen.len();
    c.rpc("terminal.close", json!({"term": t2})).await;
    c.until_after(mark, |m| m["t"] == "term_exit" && m["term"] == t2).await;
    c.until_after(mark, |m| m["t"] == "snapshot" && m["watch"] == 9 && m["rows"] == json!([])).await;
}

/// Allow the latest permission request and wait for the turn it holds up to end.
/// Each turn of the fake asks once, so turn `turns` is held up by the `turns`th request.
async fn finish_turn(c: &mut Client, sid: &Value, turns: usize) {
    let requests = |c: &Client| -> Vec<Value> {
        let all = c.seen.iter().filter(|m| m["t"] == "events").flat_map(kinds_in);
        all.filter(|(k, _)| k == "permission.requested").map(|(_, b)| b["request_id"].clone()).collect()
    };
    while requests(c).len() < turns {
        c.until(|m| m["t"] == "events").await;
    }
    let request_id = requests(c)[turns - 1].clone();
    c.rpc("session.answer", json!({"session": sid, "request_id": request_id, "decision": {"behavior": "allow"}})).await;
    c.until(|m| session_row_matches(m, |r| r["id"] == *sid && r["status"] == "idle" && r["turns"] == turns)).await;
}

#[tokio::test]
async fn model_and_effort_change_per_message() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);
    let (app, addr) = boot(tmp.path(), Duration::from_secs(3600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    c.send(json!({"t": "watch", "id": 2, "view": "sessions", "scope": project})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 2).await;

    let created = c
        .rpc("session.create", json!({"project": project, "prompt": "first", "model": "sonnet", "effort": "low"}))
        .await;
    let (sid, stream) = (created["id"].clone(), created["stream"].as_str().unwrap().to_owned());
    c.send(json!({"t": "sub", "id": 3, "filter": {"stream": stream}, "from": 1})).await;
    c.until(|m| m["t"] == "live" && m["sub"] == 3).await;
    let row = c.until_after(0, |m| session_row_matches(m, |r| r["id"] == sid && r["alive"] == true)).await;
    assert_eq!((&row["upsert"][0]["model"], &row["upsert"][0]["effort"]), (&json!("sonnet"), &json!("low")));
    let wpath = Path::new(row["upsert"][0]["workspace"]["path"].as_str().unwrap()).to_owned();
    let gitdir = git_out_path(&wpath, "--git-dir");
    let args = std::fs::read_to_string(gitdir.join("atelier-fake-args")).unwrap();
    assert!(args.contains("--model sonnet") && args.contains("--effort low"), "{args}");
    finish_turn(&mut c, &sid, 1).await;

    // Switched on the live process, before the message's turn begins.
    let send = |text: &str, settings: Value| json!({"session": sid, "text": text, "settings": settings});
    c.rpc("session.send", send("second", json!({"model": "opus", "effort": "high"}))).await;
    let row = c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["model"] == "opus")).await;
    assert_eq!(row["upsert"][0]["effort"], "high");
    finish_turn(&mut c, &sid, 2).await;
    // The same settings again change nothing; a blank model and no effort are the defaults.
    c.rpc("session.send", send("third", json!({"model": "opus", "effort": "high"}))).await;
    finish_turn(&mut c, &sid, 3).await;
    c.rpc("session.send", send("fourth", json!({"model": " ", "effort": null}))).await;
    finish_turn(&mut c, &sid, 4).await;
    // A model the agent refuses: the refusal is logged and the turn runs on what it had.
    c.rpc("session.send", send("fifth", json!({"model": "nonsense"}))).await;
    finish_turn(&mut c, &sid, 5).await;

    // A stopped process starts again with the newest settings.
    c.rpc("session.stop", json!({"session": sid})).await;
    c.until(|m| session_row_matches(m, |r| r["id"] == sid && r["alive"] == false)).await;
    c.rpc("session.send", send("sixth", json!({"model": "haiku", "effort": "max"}))).await;
    finish_turn(&mut c, &sid, 6).await;

    let turns = std::fs::read_to_string(gitdir.join("atelier-fake-turns")).unwrap();
    assert_eq!(
        turns.lines().collect::<Vec<_>>(),
        ["sonnet low", "opus high", "opus high", "default default", "default default", "haiku max"]
    );
    let events: Vec<(String, Value)> = c.seen.iter().filter(|m| m["t"] == "events").flat_map(kinds_in).collect();
    let configured: Vec<&Value> = events.iter().filter(|(k, _)| k == "session.configured").map(|(_, b)| b).collect();
    assert_eq!(
        configured,
        [
            &json!({"model": "opus", "effort": "high"}),
            &json!({}),
            &json!({"model": "nonsense"}),
            &json!({"model": "haiku", "effort": "max"})
        ]
    );
    // Each change sits right before the message it came with.
    let at = events.iter().position(|(k, _)| k == "session.configured").unwrap();
    assert_eq!((events[at + 1].0.as_str(), events[at + 1].1["text"].as_str()), ("user.message", Some("second")));
    let refusals = events.iter().filter(|(k, b)| k == "cc.control_response" && b["response"]["subtype"] == "error");
    assert_eq!(refusals.count(), 1);

    c.rpc("session.stop", json!({"session": sid})).await;
    c.until(|m| session_row_matches(m, |r| r["alive"] == false)).await;
    drop(c);
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn a_project_made_a_repository_later_can_have_worktrees() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("plain");
    std::fs::create_dir(&dir).unwrap();
    let (_app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;

    c.send(json!({"t": "watch", "id": 1, "view": "projects"})).await;
    c.until(|m| m["t"] == "snapshot").await;
    let project = c.rpc("project.add", json!({"path": dir.to_str().unwrap()})).await["id"].clone();
    let patch = c.until(|m| m["t"] == "patch" && m["watch"] == 1).await;
    assert_eq!(patch["upsert"][0]["is_git"], false);
    let err = rpc_err(&mut c, "session.create", json!({"project": project, "prompt": "hi"})).await;
    assert!(err.contains("not a git repository"), "{err}");

    git(&dir, &["init", "-q"]);
    git(&dir, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);
    // The watcher notices `.git` appearing and records it.
    c.until(|m| m["t"] == "patch" && m["watch"] == 1 && m["upsert"][0]["is_git"] == true).await;

    c.send(json!({"t": "watch", "id": 2, "view": "sessions", "scope": project})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 2).await;
    c.rpc("session.create", json!({"project": project, "prompt": "hi"})).await;
    let row = c.until(|m| session_row_matches(m, |r| r["workspace"]["mode"] == "worktree")).await;
    assert!(Path::new(row["upsert"][0]["workspace"]["path"].as_str().unwrap()).join(".git").exists());
}

#[tokio::test]
async fn links_view_gathers_addresses_from_files_and_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = repo_with_commit(tmp.path()).await;
    let tickets = repo.join(".atelier/tickets");
    std::fs::create_dir_all(&tickets).unwrap();
    let ticket = tickets.join("AT-1.md");
    std::fs::write(&ticket, "---\nid: AT-1\nstatus: open\n---\nThe bug is at://code/src/main.rs#L3-9.\n").unwrap();
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    let p = project.as_str().unwrap();
    let created = c
        .rpc("session.create", json!({"project": project, "ticket": "AT-1", "prompt": "Fix at://ticket/AT-1 please"}))
        .await;
    let sid = created["id"].as_str().unwrap().to_owned();

    // A ticket's links: what it points at (from its file) and what points at it (the session, twice over).
    c.send(json!({"t": "watch", "id": 3, "view": "links", "scope": format!("p/{p}/ticket/AT-1")})).await;
    let rels = |c: &Client| {
        let mut rels: Vec<String> = c
            .seen
            .iter()
            .filter(|m| m["watch"] == 3)
            .flat_map(|m| m["rows"].as_array().or(m["upsert"].as_array()).cloned().unwrap_or_default())
            .map(|r| {
                format!(
                    "{} {} {}",
                    r["src"].as_str().unwrap(),
                    r["rel"].as_str().unwrap(),
                    r["dst_url"].as_str().unwrap()
                )
            })
            .collect();
        rels.sort();
        rels.dedup();
        rels
    };
    let want = [
        format!("p/{p}/ticket/AT-1 mentions at://code/src/main.rs#L3-9"),
        format!("s/{sid} mentions at://ticket/AT-1"),
        format!("s/{sid} works-on at://ticket/AT-1"),
    ];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while rels(&c) != want {
        assert!(tokio::time::Instant::now() < deadline, "{:?}", rels(&c));
        let _ =
            tokio::time::timeout(Duration::from_millis(200), c.until(|m| m["watch"] == 3 && m["t"] == "patch")).await;
    }

    // Editing the file drops the link it no longer has, and the code range's own watch hears it.
    c.send(json!({"t": "watch", "id": 4, "view": "links", "scope": format!("p/{p}/file/src/main.rs")})).await;
    let snap = c.until(|m| m["t"] == "snapshot" && m["watch"] == 4).await;
    let key = snap["rows"][0]["key"].clone();
    assert_eq!(snap["rows"][0]["src_url"], "at://ticket/AT-1");
    std::fs::write(&ticket, "---\nid: AT-1\nstatus: open\n---\nNo links now.\n").unwrap();
    c.until(|m| m["watch"] == 4 && m["remove"].as_array().is_some_and(|r| r.contains(&key))).await;
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn comments_on_a_file_are_watched_and_link_from_it() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = repo_with_commit(tmp.path()).await;
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    let mut c = Client::connect(addr, "secret").await;
    let project = c.rpc("project.add", json!({"path": repo.to_str().unwrap()})).await["id"].clone();
    let p = project.as_str().unwrap().to_owned();

    c.send(json!({"t": "watch", "id": 5, "view": "comments", "scope": format!("{p}/src/main.rs")})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 5).await;
    c.send(json!({"t": "watch", "id": 6, "view": "links", "scope": format!("p/{p}/ticket/AT-3")})).await;
    c.until(|m| m["t"] == "snapshot" && m["watch"] == 6).await;
    let quote = json!({"exact": "fn main", "prefix": "", "suffix": "() {", "hash": "00"});
    let id = c
        .rpc(
            "comment.add",
            json!({"project": project, "path": "src/main.rs", "quote": quote, "text": "Part of at://ticket/AT-3"}),
        )
        .await["id"]
        .as_i64()
        .unwrap();
    let up = c.until(|m| m["watch"] == 5 && m["t"] == "patch").await;
    assert_eq!(up["upsert"][0]["quote"]["exact"], "fn main");
    assert_eq!(up["upsert"][0]["actor"], "user");
    let link = c.until(|m| m["watch"] == 6 && m["t"] == "patch").await;
    assert_eq!(link["upsert"][0]["src_url"], format!("at://doc/src/main.rs#comment-{id}"));

    c.rpc("comment.add", json!({"project": project, "path": "", "text": "ok", "reply_to": id})).await;
    let reply = c
        .until(|m| m["watch"] == 5 && m["t"] == "patch" && m["upsert"][0]["thread"] == id && m["upsert"][0]["id"] != id)
        .await;
    assert_eq!(reply["upsert"][0]["path"], "src/main.rs");
    c.rpc("comment.resolve", json!({"project": project, "id": id, "resolved": true})).await;
    c.until(|m| m["watch"] == 5 && m["upsert"][0]["resolved"] == true).await;
    let err = rpc_err(&mut c, "comment.add", json!({"project": project, "path": "../x", "text": "no"})).await;
    assert!(err.contains("inside the project"), "{err}");

    // Deleting the thread takes its reply, and the link its text made.
    let from = c.seen.len();
    c.rpc("comment.delete", json!({"project": project, "id": id})).await;
    let gone = c.until_after(from, |m| m["watch"] == 5 && m["remove"].as_array().is_some_and(|r| r.len() == 2)).await;
    assert!(gone["remove"].as_array().unwrap().contains(&json!(id.to_string())));
    c.until_after(from, |m| m["watch"] == 6 && m["remove"].as_array().is_some_and(|r| !r.is_empty())).await;
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn large_messages_arrive_deflated_only_for_clients_that_ask() {
    use std::io::Read;
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);
    let prompt = "a long prompt that compresses well ".repeat(1000);
    let mut plain = Client::connect(addr, "secret").await;
    let (_, _, stream) = session_in_project(&mut plain, &repo, &prompt).await;

    // An old client: the same history as text.
    plain.send(json!({"t": "sub", "id": 7, "filter": {"stream": stream}, "from": 1})).await;
    plain.until(|m| m["t"] == "live" && m["sub"] == 7).await;
    assert!(plain.event_kinds().contains(&"user.message".to_owned()));

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await.unwrap();
    let hello = json!({"t": "hello", "protocol": 1, "client": "e2e", "token": "secret", "deflate": true});
    ws.send(Message::Text(hello.to_string().into())).await.unwrap();
    ws.send(Message::Text(json!({"t": "sub", "id": 1, "filter": {"stream": stream}, "from": 1}).to_string().into()))
        .await
        .unwrap();
    let mut msgs = Vec::new();
    let mut deflated = 0;
    while !msgs.iter().any(|m: &Value| m["t"] == "live") {
        let frame = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.unwrap().unwrap().unwrap();
        let text = match frame {
            Message::Text(t) => t.to_string(),
            Message::Binary(b) => {
                assert_eq!(b[..4], atelier_proto::DEFLATED.to_be_bytes());
                deflated += 1;
                let mut s = String::new();
                flate2::read::ZlibDecoder::new(&b[4..]).read_to_string(&mut s).unwrap();
                s
            }
            _ => continue,
        };
        msgs.push(serde_json::from_str(&text).unwrap());
    }
    assert_eq!(msgs[0]["t"], "welcome", "small messages stay text");
    assert_eq!(deflated, 1, "only the history page is large");
    let events = msgs.iter().find(|m| m["t"] == "events").unwrap();
    assert!(events["events"].as_array().unwrap().iter().any(|e| e["body"]["text"] == prompt));
    app.supervisor.shutdown().await;
}

#[tokio::test]
async fn pings_are_answered_with_pongs() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let (app, addr) = boot(tmp.path(), Duration::from_secs(600)).await;
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);
    let mut c = Client::connect(addr, "secret").await;
    let (_, _, stream) = session_in_project(&mut c, &repo, "hello").await;

    // A ping sent right behind a sub's history is answered, with its number, and the history still arrives whole.
    let from = c.seen.len();
    c.send(json!({"t": "sub", "id": 7, "filter": {"stream": stream}, "from": 1})).await;
    c.send(json!({"t": "ping", "n": 41})).await;
    c.until_after(from, |m| m["t"] == "pong" && m["n"] == 41).await;
    c.until_after(from, |m| m["t"] == "live" && m["sub"] == 7).await;
    assert!(c.event_kinds().contains(&"user.message".to_owned()));
    c.send(json!({"t": "ping", "n": 42})).await;
    c.until(|m| m["t"] == "pong" && m["n"] == 42).await;
    app.supervisor.shutdown().await;
}
