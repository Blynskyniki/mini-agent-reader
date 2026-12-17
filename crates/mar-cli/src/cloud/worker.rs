//! Each lease owns an OS process and its own transport, cookies and JS heaps.
//! An expired command is never replayed, even if it might have been a GET.
use crate::{pipeline::RenderOptions, session::Session};
use anyhow::{Context, Result, bail};
use mar_net::{ClientConfig, HttpClient};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

pub fn run(config: ClientConfig, options: RenderOptions) -> Result<()> {
    #[cfg(unix)]
    limits()?;
    let client = HttpClient::new(config);
    let mut session = Session::isolated()?;
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let cmd: Value = serde_json::from_str(&line?)?;
        if cmd["op"] == "_ready" {
            writeln!(out, "true")?;
            out.flush()?;
            continue;
        }
        let reply = match session.call(&client, &options, &cmd) {
            Ok(value) => value,
            Err(e) => json!({"error":e.to_string()}),
        };
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}

pub struct Worker {
    child: Child,
    tx: SyncSender<Value>,
    rx: Receiver<Value>,
}

impl Worker {
    pub fn spawn() -> Result<Self> {
        let mut child = Command::new(std::env::current_exe()?)
            .args(redacted_args())
            .env("MAR_TOKEN", "internal")
            .env_remove("MAR_SESSION_KEY")
            .env_remove("MAR_SESSION_URL")
            .env("MAR_INTERNAL_WORKER", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().context("missing worker stdin")?;
        let mut output = BufReader::new(child.stdout.take().context("missing worker stdout")?);
        let (tx, requests) = mpsc::sync_channel::<Value>(1);
        let (results, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            for cmd in requests {
                let mut line = String::new();
                if writeln!(input, "{cmd}").is_err() || output.read_line(&mut line).is_err() {
                    break;
                }
                let Ok(reply) = serde_json::from_str(&line) else {
                    break;
                };
                if results.send(reply).is_err() {
                    break;
                }
            }
        });
        let mut worker = Self { child, tx, rx };
        anyhow::ensure!(
            worker.execute(json!({"op":"_ready"}), Duration::from_secs(10))? == true,
            "worker startup failed"
        );
        Ok(worker)
    }
    pub fn execute(&mut self, cmd: Value, timeout: Duration) -> Result<Value> {
        self.tx
            .try_send(cmd)
            .map_err(|_| anyhow::anyhow!("worker unavailable"))?;
        match self.rx.recv_timeout(timeout) {
            Ok(v) => Ok(v),
            Err(_) => {
                let _ = self.child.kill();
                bail!("worker failed or timed out; action outcome unknown")
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Optional hard limits cover native allocations and work outside QuickJS.
/// Lower only the child process's soft and hard limits. Never raise an
/// inherited ceiling. CPU seconds accumulate for the lifetime of a lease.
#[cfg(unix)]
fn limits() -> Result<()> {
    fn budget(name: &str) -> Result<Option<u64>> {
        let Some(value) = std::env::var_os(name) else {
            return Ok(None);
        };
        let n = value.to_string_lossy().parse::<u64>()?;
        anyhow::ensure!(n > 0, "{name} must be positive");
        Ok(Some(n))
    }
    let cpu = budget("MAR_WORKER_CPU_SECS")?;
    let memory = budget("MAR_WORKER_AS_MB")?.map(|n| n.saturating_mul(1024 * 1024));
    for (resource, limit) in [(libc::RLIMIT_CPU, cpu), (libc::RLIMIT_AS, memory)] {
        if let Some(value) = limit {
            let mut r = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: valid rlimit buffer, resources from libc, current process only.
            if unsafe { libc::getrlimit(resource, &mut r) } != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            r.rlim_cur = r.rlim_cur.min(value as libc::rlim_t);
            r.rlim_max = r.rlim_cur;
            // SAFETY: the initialized limit can only have been reduced.
            if unsafe { libc::setrlimit(resource, &r) } != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
    }
    Ok(())
}

fn redacted_args() -> Vec<std::ffi::OsString> {
    let mut args = std::env::args_os().skip(1);
    let mut flags = Vec::new();
    while let Some(flag) = args.next() {
        if flag == "--token" {
            args.next();
            continue;
        }
        if flag.to_string_lossy().starts_with("--token=") {
            continue;
        }
        flags.push(flag)
    }
    flags
}
