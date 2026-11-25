//! Shells in pseudo-terminals, owned by the server so they outlive any client: start a build on the laptop, watch
//! it finish on the phone. Deliberately not in the log: a terminal's bytes are ephemera (and often secrets).
//!
//! Output goes into a ring of the most recent bytes, addressed by absolute offset. Each attached client has a pump
//! (in `sync`) that reads the ring from where it got to and sends what it may within a window the client
//! acknowledges. So a flood (`yes`) coalesces into a few large frames rather than many small ones, can't fill a
//! connection's outbox, and a client that falls a whole ring behind is replayed from what's left.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use atelier_core::{ProjectId, SessionId};
use atelier_proto::{TermId, TermRow};
use tokio::io::unix::AsyncFd;
use tokio::sync::{Notify, mpsc, watch};

/// Recent output kept per terminal: what a newly attached client is replayed.
const RING: usize = 256 * 1024;
const READ_CHUNK: usize = 64 * 1024;
/// How long output may keep arriving after the shell exits (its last words, a background job's) before the
/// terminal is gone.
const LINGER: Duration = Duration::from_millis(200);

#[derive(Clone)]
pub struct Terminals {
    inner: Arc<Inner>,
}

struct Inner {
    /// `ATELIER_SHELL`; otherwise `$SHELL`, then the account's login shell.
    shell: Option<PathBuf>,
    next: AtomicU32,
    terms: Mutex<HashMap<TermId, Arc<Term>>>,
    /// Bumped whenever a terminal comes, goes, or its row changes.
    changed: watch::Sender<u64>,
    /// Look at foreground programs soon (after Enter, or output from a busy terminal).
    poke: Arc<Notify>,
}

/// The state of a terminal's output, for pumps to wait on.
#[derive(Debug, Clone, Copy, Default)]
pub struct Output {
    /// Offset just past the last byte read from the shell.
    pub end: u64,
    /// The shell has exited and every byte it wrote is in the ring.
    pub done: bool,
    pub code: Option<i32>,
}

pub struct Term {
    pub id: TermId,
    project: ProjectId,
    session: Option<SessionId>,
    cwd: String,
    created_at: i64,
    shell_name: String,
    pid: i32,
    fd: Arc<AsyncFd<OwnedFd>>,
    input: mpsc::UnboundedSender<Vec<u8>>,
    ring: Mutex<Ring>,
    out: watch::Sender<Output>,
    /// (title, busy)
    fg: Mutex<(String, bool)>,
}

impl Terminals {
    /// Must be called inside the runtime: it starts the foreground-program watcher.
    pub fn new(shell: Option<PathBuf>) -> Self {
        let inner = Arc::new(Inner {
            shell,
            next: AtomicU32::new(1),
            terms: Mutex::default(),
            changed: watch::channel(0).0,
            poke: Arc::default(),
        });
        tokio::spawn(watch_foreground(Arc::downgrade(&inner), inner.poke.clone()));
        Self { inner }
    }

    /// Start a login shell in `cwd`.
    pub fn open(
        &self,
        project: ProjectId,
        session: Option<SessionId>,
        cwd: String,
        cols: u16,
        rows: u16,
    ) -> Result<TermId> {
        if !std::path::Path::new(&cwd).is_dir() {
            bail!("{cwd} is not a directory on the server");
        }
        let (master, slave) = openpty(cols, rows)?;
        let shell = self.inner.shell.clone().unwrap_or_else(login_shell);
        let mut cmd = tokio::process::Command::new(&shell);
        cmd.arg("-l")
            .current_dir(&cwd)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("TERM_PROGRAM", "Atelier")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // The server's own settings mustn't leak into the shell: `make dev` there would find this server's home.
        for (k, _) in std::env::vars_os() {
            let k = k.to_string_lossy();
            if k.starts_with("ATELIER_") || k == "CLAUDECODE" || k.starts_with("CLAUDE_CODE_") {
                cmd.env_remove(&*k);
            }
        }
        if ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|k| std::env::var_os(k).is_none()) {
            // launchd starts us with no locale; without one shells treat input as ASCII.
            cmd.env("LANG", "en_US.UTF-8");
        }
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                // Its own session, with the terminal as its controlling tty: job control and ^C work.
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().with_context(|| format!("starting {}", shell.display()))?;
        // Close our copies of the slave, or the master never sees the shell hang up.
        drop(cmd);
        let pid = child.id().context("the shell exited at once")? as i32;

        // SAFETY: `master` is an owned, open fd that nothing else closes or replaces while the AsyncFd holds it.
        let fd = Arc::new(unsafe { AsyncFd::register(master)? });
        let (input, input_rx) = mpsc::unbounded_channel();
        let shell_name = shell.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "shell".into());
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        tracing::info!("terminal {id} opened in {cwd}");
        let term = Arc::new(Term {
            id,
            project,
            session,
            cwd,
            created_at: now_ms(),
            fg: Mutex::new((shell_name.clone(), false)),
            shell_name,
            pid,
            fd,
            input,
            ring: Mutex::new(Ring::default()),
            out: watch::channel(Output::default()).0,
        });
        tokio::spawn(write_input(term.fd.clone(), input_rx));
        tokio::spawn(run(Arc::downgrade(&self.inner), term.clone(), child));
        self.inner.terms.lock().unwrap().insert(id, term);
        self.inner.bump();
        Ok(id)
    }

    pub fn get(&self, id: TermId) -> Option<Arc<Term>> {
        self.inner.terms.lock().unwrap().get(&id).cloned()
    }

    pub fn list(&self) -> Vec<TermRow> {
        let mut rows: Vec<_> = self.inner.terms.lock().unwrap().values().map(|t| t.row()).collect();
        rows.sort_by_key(|r| r.id);
        rows
    }

    /// Changes whenever [`Self::list`] would.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.inner.changed.subscribe()
    }

    pub fn write(&self, id: TermId, bytes: Vec<u8>) {
        if bytes.contains(&b'\r') {
            self.inner.poke.notify_one();
        }
        if let Some(t) = self.get(id) {
            let _ = t.input.send(bytes);
        }
    }

    pub fn close(&self, id: TermId) -> Result<()> {
        self.get(id).context("no such terminal")?.hang_up();
        Ok(())
    }

    pub fn close_session(&self, session: &SessionId) {
        self.close_where(|t| t.session.as_ref() == Some(session));
    }

    pub fn close_project(&self, project: &ProjectId) {
        self.close_where(|t| &t.project == project);
    }

    pub fn shutdown(&self) {
        self.close_where(|_| true);
    }

    fn close_where(&self, f: impl Fn(&Term) -> bool) {
        let terms: Vec<_> = self.inner.terms.lock().unwrap().values().filter(|t| f(t)).cloned().collect();
        for t in terms {
            t.hang_up();
        }
    }
}

impl Inner {
    fn bump(&self) {
        self.changed.send_modify(|n| *n += 1);
    }
}

impl Term {
    pub fn output(&self) -> watch::Receiver<Output> {
        self.out.subscribe()
    }

    /// Up to `max` bytes from offset `from`, and the offset they really start at: later than `from` if the ring
    /// has already dropped it.
    pub fn read(&self, from: u64, max: usize) -> (u64, Vec<u8>) {
        self.ring.lock().unwrap().read(from, max)
    }

    pub fn replay_start(&self) -> u64 {
        self.ring.lock().unwrap().replay_start()
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let ws = winsize(cols, rows);
        // SAFETY: TIOCSWINSZ reads one winsize; the fd is open while `self` is.
        unsafe { libc::ioctl(self.fd.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) };
    }

    fn hang_up(&self) {
        if self.out.borrow().done {
            return;
        }
        // The shell leads its own process group (setsid), so this reaches its jobs too.
        // SAFETY: plain syscall.
        unsafe { libc::kill(-self.pid, libc::SIGHUP) };
        let (pid, mut out) = (self.pid, self.output());
        tokio::spawn(async move {
            // Something that ignores the hang-up doesn't get to keep the terminal.
            if tokio::time::timeout(Duration::from_secs(3), out.wait_for(|o| o.done)).await.is_err() {
                // SAFETY: plain syscall.
                unsafe { libc::kill(-pid, libc::SIGKILL) };
            }
        });
    }

    fn row(&self) -> TermRow {
        let (title, busy) = self.fg.lock().unwrap().clone();
        TermRow {
            id: self.id,
            project: self.project.clone(),
            session: self.session.clone(),
            cwd: self.cwd.clone(),
            title,
            busy,
            created_at: self.created_at,
        }
    }

    /// The foreground program: the shell itself, or what it's running.
    fn foreground(&self) -> (String, bool) {
        // SAFETY: plain syscall on an open fd.
        let pg = unsafe { libc::tcgetpgrp(self.fd.as_raw_fd()) };
        if pg <= 0 || pg == self.pid {
            return (self.shell_name.clone(), false);
        }
        (process_name(pg).unwrap_or_else(|| self.shell_name.clone()), true)
    }
}

/// Reads the shell's output into the ring until it and everything sharing its terminal have gone.
async fn run(inner: Weak<Inner>, term: Arc<Term>, mut child: tokio::process::Child) {
    let mut buf = vec![0u8; READ_CHUNK];
    let mut code = None;
    let mut exited = false;
    let linger = tokio::time::sleep(Duration::MAX);
    tokio::pin!(linger);
    loop {
        tokio::select! {
            r = term.fd.readable() => {
                let Ok(mut guard) = r else { break };
                match guard.try_io(|fd| read(fd.as_raw_fd(), &mut buf)) {
                    Ok(Ok(0)) => break,
                    Ok(Ok(n)) => {
                        term.ring.lock().unwrap().push(&buf[..n]);
                        term.out.send_modify(|o| o.end += n as u64);
                        if term.fg.lock().unwrap().1 && let Some(i) = inner.upgrade() {
                            i.poke.notify_one();
                        }
                    }
                    Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                    // EIO: every process holding the terminal has closed it.
                    Ok(Err(_)) => break,
                    Err(_would_block) => {}
                }
            }
            s = child.wait(), if !exited => {
                exited = true;
                code = s.ok().and_then(|s| s.code());
                linger.as_mut().reset(tokio::time::Instant::now() + LINGER);
            }
            _ = &mut linger, if exited => break,
        }
    }
    if !exited {
        code = match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
            Ok(s) => s.ok().and_then(|s| s.code()),
            Err(_) => {
                let _ = child.start_kill();
                None
            }
        };
    }
    tracing::info!("terminal {} exited ({code:?})", term.id);
    term.out.send_modify(|o| {
        o.done = true;
        o.code = code;
    });
    if let Some(inner) = inner.upgrade() {
        inner.terms.lock().unwrap().remove(&term.id);
        inner.bump();
    }
}

async fn write_input(fd: Arc<AsyncFd<OwnedFd>>, mut rx: mpsc::UnboundedReceiver<Vec<u8>>) {
    while let Some(bytes) = rx.recv().await {
        let mut rest = &bytes[..];
        while !rest.is_empty() {
            let Ok(mut guard) = fd.writable().await else { return };
            match guard.try_io(|fd| write(fd.as_raw_fd(), rest)) {
                Ok(Ok(n)) => rest = &rest[n..],
                Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                Ok(Err(_)) => return,
                Err(_would_block) => {}
            }
        }
    }
}

/// Keeps each terminal's title and busy flag current. Asks the kernel once a second while there are terminals,
/// and soon after a poke; never while there are none.
async fn watch_foreground(inner: Weak<Inner>, poke: Arc<Notify>) {
    let poked = || async {
        poke.notified().await;
        // Let the program get going (or the prompt come back) before looking.
        tokio::time::sleep(Duration::from_millis(150)).await;
    };
    loop {
        // Held only while looking, so the watcher never keeps the terminals alive.
        let idle = {
            let Some(i) = inner.upgrade() else { return };
            let terms: Vec<_> = i.terms.lock().unwrap().values().cloned().collect();
            let mut changed = false;
            for t in &terms {
                let now = t.foreground();
                let mut fg = t.fg.lock().unwrap();
                if *fg != now {
                    *fg = now;
                    changed = true;
                }
            }
            if changed {
                i.bump();
            }
            terms.is_empty()
        };
        if idle {
            poked().await;
        } else {
            tokio::select! {
                _ = poked() => {}
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }
}

#[derive(Default)]
struct Ring {
    buf: VecDeque<u8>,
    /// Offset of `buf[0]`.
    start: u64,
}

impl Ring {
    fn end(&self) -> u64 {
        self.start + self.buf.len() as u64
    }

    fn push(&mut self, bytes: &[u8]) {
        let bytes = &bytes[bytes.len().saturating_sub(RING)..];
        let over = (self.buf.len() + bytes.len()).saturating_sub(RING);
        self.buf.drain(..over);
        self.start += over as u64;
        self.buf.extend(bytes);
    }

    fn read(&self, from: u64, max: usize) -> (u64, Vec<u8>) {
        let from = from.clamp(self.start, self.end());
        let i = (from - self.start) as usize;
        let n = max.min(self.buf.len() - i);
        let (a, b) = self.buf.as_slices();
        let mut out = Vec::with_capacity(n);
        if i < a.len() {
            let take = n.min(a.len() - i);
            out.extend_from_slice(&a[i..i + take]);
            out.extend_from_slice(&b[..n - take]);
        } else {
            out.extend_from_slice(&b[i - a.len()..i - a.len() + n]);
        }
        (from, out)
    }

    /// Where a replay starts: once the ring has dropped bytes, just after a line break, so it doesn't begin
    /// halfway through an escape sequence or a UTF-8 character.
    fn replay_start(&self) -> u64 {
        if self.start == 0 {
            return 0;
        }
        match self.buf.iter().take(8192).position(|&c| c == b'\n') {
            Some(i) => self.start + i as u64 + 1,
            None => self.start,
        }
    }
}

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize { ws_row: rows.clamp(1, 1000), ws_col: cols.clamp(1, 1000), ws_xpixel: 0, ws_ypixel: 0 }
}

/// (master, slave), both close-on-exec (agents' processes mustn't inherit them) and the master non-blocking.
fn openpty(cols: u16, rows: u16) -> Result<(OwnedFd, OwnedFd)> {
    let (mut m, mut s): (RawFd, RawFd) = (-1, -1);
    let mut ws = winsize(cols, rows);
    // SAFETY: out-pointers to locals; null name and termios are allowed.
    if unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null_mut(), &mut ws) } < 0 {
        return Err(io::Error::last_os_error()).context("openpty");
    }
    // SAFETY: openpty just returned these, and nothing else owns them.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) };
    for fd in [m, s] {
        // SAFETY: fcntl on fds we own.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    // SAFETY: as above.
    unsafe { libc::fcntl(m, libc::F_SETFL, libc::fcntl(m, libc::F_GETFL) | libc::O_NONBLOCK) };
    Ok((master, slave))
}

fn read(fd: RawFd, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: `buf` is valid for `buf.len()` bytes.
    let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
}

fn write(fd: RawFd, buf: &[u8]) -> io::Result<usize> {
    // SAFETY: `buf` is valid for `buf.len()` bytes.
    let n = unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) };
    if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
}

/// `$SHELL`, else the account's shell (launchd doesn't set `$SHELL`), else zsh.
fn login_shell() -> PathBuf {
    if let Some(s) = std::env::var_os("SHELL").filter(|s| !s.is_empty()) {
        return s.into();
    }
    // SAFETY: getpwuid returns a pointer into static storage or null; we copy out before returning.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_shell.is_null() {
            let s = std::ffi::CStr::from_ptr((*pw).pw_shell).to_string_lossy().into_owned();
            if !s.is_empty() {
                return s.into();
            }
        }
    }
    "/bin/zsh".into()
}

#[cfg(target_os = "macos")]
fn process_name(pid: i32) -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is valid for its length.
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

#[cfg(not(target_os = "macos"))]
fn process_name(pid: i32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim_end().to_owned())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_the_newest_bytes_by_offset() {
        let mut r = Ring::default();
        r.push(b"hello ");
        r.push(b"world");
        assert_eq!(r.read(0, 100), (0, b"hello world".to_vec()));
        assert_eq!(r.read(6, 3), (6, b"wor".to_vec()));
        assert_eq!(r.read(11, 10), (11, vec![]));

        let big = vec![b'x'; RING];
        r.push(&big);
        assert_eq!(r.start, 11);
        assert_eq!(r.end(), 11 + RING as u64);
        // Asking for dropped bytes gets the oldest still held, and says so.
        let (from, bytes) = r.read(3, 4);
        assert_eq!((from, bytes.len()), (11, 4));
    }

    #[test]
    fn ring_reads_across_the_wrap() {
        let mut r = Ring::default();
        r.push(&vec![b'a'; RING - 4]);
        r.push(b"bbbbbbbb"); // drops 4 a's; the deque now wraps
        let (from, bytes) = r.read(r.end() - 10, 10);
        assert_eq!(from, r.end() - 10);
        assert_eq!(bytes, b"aabbbbbbbb");
    }

    #[test]
    fn a_replay_starts_after_a_line_break_once_bytes_were_dropped() {
        let mut r = Ring::default();
        r.push(b"one\ntwo\n");
        assert_eq!(r.replay_start(), 0);
        r.push(&vec![b'.'; RING - 2]);
        // Dropped "one\ntw"... the first whole line is the run of dots after "o\n".
        assert_eq!(r.start, 6);
        assert_eq!(r.replay_start(), 8);
    }
}
