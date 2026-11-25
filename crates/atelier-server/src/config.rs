use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};

pub use atelier_proto::local::DEFAULT_PORT;

#[derive(Debug, Clone)]
pub struct Config {
    /// Data directory: database, token, worktrees. `ATELIER_HOME`, default `~/.atelier`.
    pub home: PathBuf,
    /// `ATELIER_LISTEN` / `--listen`, default `127.0.0.1:7747`.
    pub listen: SocketAddr,
    /// `ATELIER_LISTEN_TAILSCALE=1`: also listen on this node's tailnet IPv4
    /// address (same port as `listen`). Never 0.0.0.0.
    pub listen_tailscale: bool,
    /// `ATELIER_TAILSCALE_BIN`, default: the usual install locations, then PATH.
    pub tailscale_bin: PathBuf,
    /// `ATELIER_CLAUDE_BIN`, default `claude` (from PATH).
    pub claude_bin: PathBuf,
    /// Where Claude Code keeps its history (`<dir>/projects/<slug>/*.jsonl`). `ATELIER_CLAUDE_HOME`,
    /// default `~/.claude`.
    pub claude_home: PathBuf,
    /// `ATELIER_IDLE_SECS`, default 600: an agent process whose session has been idle this long is stopped
    /// and resumed on the next message.
    pub idle_timeout: Duration,
    /// Ask the agent for a title after each session's first turn. `ATELIER_AUTO_TITLE=0` turns it off.
    pub auto_title: bool,
    /// The shell terminals run. `ATELIER_SHELL`, default `$SHELL`, then the account's login shell.
    pub shell: Option<PathBuf>,
    /// How far and wide agents may spawn sessions.
    pub spawn: SpawnLimits,
    /// Shared secret clients present in `hello`. Generated on first run and
    /// stored in `<home>/token`. `None` disables auth (tests only).
    pub token: Option<String>,
}

/// Limits on agents starting sessions (`spawn`). `ATELIER_SPAWN_DEPTH` / `ATELIER_SPAWN_CHILDREN`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnLimits {
    /// How many levels below a person-started session a spawned session may be.
    pub max_depth: u32,
    /// Spawned children of one session that may be running or waiting at once.
    pub max_live_children: u32,
}

impl Default for SpawnLimits {
    fn default() -> Self {
        Self { max_depth: 3, max_live_children: 4 }
    }
}

impl Config {
    pub fn from_env(args: impl Iterator<Item = String>) -> Result<Self> {
        let mut home: Option<PathBuf> = None;
        let mut listen = std::env::var("ATELIER_LISTEN").ok();
        let mut args = args.skip(1);
        while let Some(a) = args.next() {
            match a.as_str() {
                "--home" => home = args.next().map(PathBuf::from),
                "--listen" => listen = args.next(),
                "-h" | "--help" => {
                    println!("atelierd [--home DIR] [--listen ADDR:PORT]");
                    println!("  ATELIER_LISTEN_TAILSCALE=1  also listen on this node's tailnet address");
                    std::process::exit(0);
                }
                other => anyhow::bail!("unknown argument {other}"),
            }
        }
        let home = home.or_else(atelier_proto::local::home).context("no home directory")?;
        std::fs::create_dir_all(&home).with_context(|| format!("creating {}", home.display()))?;
        let listen =
            listen.unwrap_or_else(|| format!("127.0.0.1:{DEFAULT_PORT}")).parse().context("bad listen address")?;
        let claude_bin = std::env::var_os("ATELIER_CLAUDE_BIN").map(PathBuf::from).unwrap_or_else(|| "claude".into());
        let claude_home = std::env::var_os("ATELIER_CLAUDE_HOME")
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))
            .context("no home directory")?;
        let auto_title = !std::env::var("ATELIER_AUTO_TITLE").is_ok_and(|v| matches!(v.as_str(), "0" | "false" | "no"));
        let listen_tailscale =
            std::env::var("ATELIER_LISTEN_TAILSCALE").is_ok_and(|v| matches!(v.as_str(), "1" | "true" | "yes"));
        let tailscale_bin = crate::tailnet::Tailscale::find_bin();
        let idle_secs: u64 = match std::env::var("ATELIER_IDLE_SECS") {
            Ok(v) => v.parse().context("ATELIER_IDLE_SECS must be a whole number of seconds")?,
            Err(_) => 600,
        };
        let number = |name: &str, default: u32| -> Result<u32> {
            match std::env::var(name) {
                Ok(v) => v.parse().with_context(|| format!("{name} must be a whole number")),
                Err(_) => Ok(default),
            }
        };
        let d = SpawnLimits::default();
        let spawn = SpawnLimits {
            max_depth: number("ATELIER_SPAWN_DEPTH", d.max_depth)?,
            max_live_children: number("ATELIER_SPAWN_CHILDREN", d.max_live_children)?,
        };
        let token = Some(atelier_proto::local::token(&home)?);
        Ok(Self {
            home,
            listen,
            listen_tailscale,
            tailscale_bin,
            claude_bin,
            claude_home,
            auto_title,
            shell: std::env::var_os("ATELIER_SHELL").filter(|s| !s.is_empty()).map(PathBuf::from),
            spawn,
            idle_timeout: Duration::from_secs(idle_secs),
            token,
        })
    }

    pub fn db_path(&self) -> PathBuf {
        self.home.join("atelier.db")
    }

    pub fn worktrees_dir(&self) -> PathBuf {
        self.home.join("worktrees")
    }

    pub fn token_ok(&self, presented: Option<&str>) -> bool {
        match (&self.token, presented) {
            (None, _) => true,
            (Some(t), Some(p)) => constant_time_eq(t.as_bytes(), p.as_bytes()),
            (Some(_), None) => false,
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
