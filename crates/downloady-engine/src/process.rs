//! Lancement des binaires externes, derrière un trait pour les tests.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::{mpsc, oneshot, watch};

/// Ce qu'il faut lancer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpawnSpec {
    pub exe: PathBuf,
    pub args: Vec<String>,
    /// Dossier ajouté en tête du PATH (yt-dlp y trouve Deno et ffmpeg).
    pub path_prepend: Option<PathBuf>,
    pub high_priority: bool,
    pub affinity: Option<u64>,
}

impl SpawnSpec {
    pub fn new(exe: impl Into<PathBuf>, args: Vec<String>) -> Self {
        Self { exe: exe.into(), args, ..Default::default() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Out(String),
    Err(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Exit {
    Code(i32),
    /// Arrêt demandé par `Killer::kill`.
    Killed,
    SpawnFailed(String),
}

/// Arrête un processus et toute sa descendance.
#[derive(Clone)]
pub struct Killer {
    killed: Arc<AtomicBool>,
    action: Arc<dyn Fn() + Send + Sync>,
}

impl Killer {
    pub fn new(action: impl Fn() + Send + Sync + 'static) -> Self {
        Self { killed: Arc::new(AtomicBool::new(false)), action: Arc::new(action) }
    }
    pub fn noop() -> Self {
        Self::new(|| {})
    }
    pub fn kill(&self) {
        if !self.killed.swap(true, Ordering::SeqCst) {
            (self.action)();
        }
    }
    pub fn was_killed(&self) -> bool {
        self.killed.load(Ordering::SeqCst)
    }
}

/// Processus lancé : ses lignes, puis son issue (envoyée après la dernière ligne).
pub struct Proc {
    pub lines: mpsc::UnboundedReceiver<Line>,
    pub exit: oneshot::Receiver<Exit>,
    pub killer: Killer,
}

pub trait ProcessRunner: Send + Sync + 'static {
    /// À appeler depuis un runtime tokio.
    fn spawn(&self, spec: SpawnSpec) -> Proc;
}

/// Jeton d'annulation partagé.
#[derive(Clone)]
pub struct CancelToken(Arc<watch::Sender<bool>>);

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }
    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }
    pub async fn cancelled(&self) {
        let mut rx = self.0.subscribe();
        loop {
            if *rx.borrow_and_update() {
                return;
            }
            if rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
}

// ── Implémentation réelle ──

pub struct RealRunner;

async fn pump<R: AsyncRead + Unpin>(r: R, tx: mpsc::UnboundedSender<Line>, out: bool) {
    let mut reader = BufReader::new(r);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let s = String::from_utf8_lossy(&buf).trim_end_matches(['\r', '\n']).to_string();
                let _ = tx.send(if out { Line::Out(s) } else { Line::Err(s) });
            }
        }
    }
}

impl ProcessRunner for RealRunner {
    fn spawn(&self, spec: SpawnSpec) -> Proc {
        let (ltx, lrx) = mpsc::unbounded_channel();
        let (etx, erx) = oneshot::channel();
        let mut cmd = tokio::process::Command::new(&spec.exe);
        cmd.args(&spec.args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(dir) = &spec.path_prepend {
            let mut parts = vec![dir.clone()];
            if let Some(p) = std::env::var_os("PATH") {
                parts.extend(std::env::split_paths(&p));
            }
            if let Ok(joined) = std::env::join_paths(parts) {
                cmd.env("PATH", joined);
            }
        }
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let msg = if e.kind() == std::io::ErrorKind::NotFound { format!("ENOENT : {e}") } else { e.to_string() };
                let _ = etx.send(Exit::SpawnFailed(msg));
                return Proc { lines: lrx, exit: erx, killer: Killer::noop() };
            }
        };

        #[cfg(windows)]
        let job = child.raw_handle().and_then(|h| crate::winjob::Job::attach(h, spec.high_priority, spec.affinity)).map(Arc::new);
        #[cfg(not(windows))]
        let job: Option<Arc<crate::winjob::Job>> = None;

        let (ktx, mut krx) = watch::channel(false);
        let job_k = job.clone();
        let killer = Killer::new(move || {
            if let Some(j) = &job_k {
                j.terminate();
            }
            let _ = ktx.send(true);
        });

        let out = tokio::spawn(pump(child.stdout.take().expect("stdout"), ltx.clone(), true));
        let err = tokio::spawn(pump(child.stderr.take().expect("stderr"), ltx, false));
        let killer_w = killer.clone();
        tokio::spawn(async move {
            let status = tokio::select! {
                s = child.wait() => s,
                _ = async { let _ = krx.wait_for(|v| *v).await; } => {
                    let _ = child.start_kill();
                    child.wait().await
                }
            };
            // Un petit-fils qui tiendrait encore les tubes ne doit pas bloquer la fin.
            let _ = tokio::time::timeout(Duration::from_secs(3), async {
                let _ = out.await;
                let _ = err.await;
            })
            .await;
            if let Some(j) = &job {
                j.terminate();
            }
            let exit = if killer_w.was_killed() {
                Exit::Killed
            } else {
                match status {
                    Ok(s) => Exit::Code(s.code().unwrap_or(-1)),
                    Err(e) => Exit::SpawnFailed(e.to_string()),
                }
            };
            let _ = etx.send(exit);
        });
        Proc { lines: lrx, exit: erx, killer }
    }
}

// ── Exécution complète ──

#[derive(Debug, Clone)]
pub struct Output {
    pub exit: Exit,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub cancelled: bool,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.exit == Exit::Code(0) && !self.timed_out && !self.cancelled
    }
}

const STDERR_KEEP: usize = 256 * 1024;

/// Lance, attend la fin (ou le délai, ou l'annulation) et rend toute la sortie.
pub async fn run_to_end(runner: &dyn ProcessRunner, spec: SpawnSpec, timeout: Duration, cancel: Option<&CancelToken>) -> Output {
    let mut p = runner.spawn(spec);
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut timed_out = false;
    let mut cancelled = false;
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let never = CancelToken::new();
    let cancel = cancel.unwrap_or(&never);
    loop {
        tokio::select! {
            l = p.lines.recv() => match l {
                Some(Line::Out(s)) => { if !stdout.is_empty() { stdout.push('\n'); } stdout.push_str(&s); }
                Some(Line::Err(s)) => {
                    stderr.push_str(&s);
                    stderr.push('\n');
                    if stderr.len() > STDERR_KEEP * 2 {
                        let cut = stderr.len() - STDERR_KEEP;
                        let cut = (cut..stderr.len()).find(|i| stderr.is_char_boundary(*i)).unwrap_or(0);
                        stderr.drain(..cut);
                    }
                }
                None => break,
            },
            _ = &mut deadline, if !timed_out && !cancelled => { timed_out = true; p.killer.kill(); }
            _ = cancel.cancelled(), if !timed_out && !cancelled => { cancelled = true; p.killer.kill(); }
        }
    }
    let exit = p.exit.await.unwrap_or(Exit::Killed);
    Output { exit, stdout, stderr, timed_out, cancelled }
}

// ── Faux lanceur (tests) ──

/// Comportement scripté d'un faux processus.
#[derive(Debug, Clone)]
pub struct FakeScript {
    pub lines: Vec<Line>,
    pub exit: Exit,
    /// Pause avant la sortie (un kill l'interrompt).
    pub hold: Duration,
}

impl FakeScript {
    pub fn ok(lines: Vec<Line>) -> Self {
        Self { lines, exit: Exit::Code(0), hold: Duration::ZERO }
    }
}

type Script = dyn Fn(&SpawnSpec) -> FakeScript + Send + Sync;

pub struct FakeRunner {
    script: Box<Script>,
    pub calls: std::sync::Mutex<Vec<SpawnSpec>>,
}

impl FakeRunner {
    pub fn new(script: impl Fn(&SpawnSpec) -> FakeScript + Send + Sync + 'static) -> Self {
        Self { script: Box::new(script), calls: Default::default() }
    }
    pub fn calls(&self) -> Vec<SpawnSpec> {
        self.calls.lock().unwrap().clone()
    }
}

impl ProcessRunner for FakeRunner {
    fn spawn(&self, spec: SpawnSpec) -> Proc {
        let s = (self.script)(&spec);
        self.calls.lock().unwrap().push(spec);
        let (ltx, lrx) = mpsc::unbounded_channel();
        let (etx, erx) = oneshot::channel();
        let (ktx, mut krx) = watch::channel(false);
        let killer = Killer::new(move || {
            let _ = ktx.send(true);
        });
        let k2 = killer.clone();
        tokio::spawn(async move {
            for l in s.lines {
                let _ = ltx.send(l);
            }
            if !s.hold.is_zero() {
                tokio::select! {
                    _ = tokio::time::sleep(s.hold) => {}
                    _ = async { let _ = krx.wait_for(|v| *v).await; } => {}
                }
            }
            drop(ltx);
            let _ = etx.send(if k2.was_killed() { Exit::Killed } else { s.exit });
        });
        Proc { lines: lrx, exit: erx, killer }
    }
}
