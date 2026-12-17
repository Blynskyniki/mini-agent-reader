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
    let client = HttpClient::new(config);
    let mut session = Session::default();
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let cmd: Value = serde_json::from_str(&line?)?;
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
            .args(std::env::args_os().skip(1))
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
        Ok(Self { child, tx, rx })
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
