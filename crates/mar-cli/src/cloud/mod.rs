mod assets;
pub mod remote;
mod view;
pub(crate) mod worker;

use crate::pipeline::RenderOptions;
use anyhow::{Context, Result, ensure};
use mar_net::ClientConfig;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};
use tiny_http::{Header, Request, Response, Server};
use worker::Worker;

type Lease = Arc<Mutex<Slot>>;
struct Slot {
    worker: Option<Worker>,
    restarts: Arc<AtomicU64>,
    agent_key: String,
    viewer: String,
    control: String,
    navigation_failed: bool,
    human: bool,
    paused: bool,
    last: Instant,
    sequence: u64,
    frame: Option<Value>,
    mirror: std::sync::Weak<Value>,
    assets: Option<Arc<assets::Assets>>,
    timeout: Duration,
}
struct Pool {
    resources: assets::Queue,
    leases: Mutex<HashMap<String, Lease>>,
    spare: Mutex<Vec<Worker>>,
    starting: std::sync::atomic::AtomicUsize,
    capacity: usize,
    timeout: Duration,
    calls: AtomicU64,
    restarts: Arc<AtomicU64>,
    expired: AtomicU64,
}

fn secret() -> Result<String> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("entropy unavailable"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Pool {
    fn create(&self) -> Result<Value> {
        let id = secret()?;
        let agent_key = secret()?;
        let viewer = secret()?;
        let control = secret()?;
        // Reserve capacity under the lock, but never wait for worker startup
        // while commands to unrelated sessions need the registry.
        {
            let leases = self.leases.lock().unwrap();
            ensure!(
                leases.len() + self.starting.load(Ordering::Relaxed) < self.capacity,
                "session capacity reached"
            );
            self.starting.fetch_add(1, Ordering::Relaxed);
        }
        let spare = self.spare.lock().unwrap().pop();
        let worker = spare.map_or_else(Worker::spawn, Ok);
        let mut leases = self.leases.lock().unwrap();
        self.starting.fetch_sub(1, Ordering::Relaxed);
        let worker = worker?;
        let response = json!({"session":id,"agent_key":agent_key,"view":format!("/view#{id}/{viewer}"),"control":format!("/view#{id}/{control}")});
        leases.insert(
            id,
            Arc::new(Mutex::new(Slot {
                worker: Some(worker),
                last: Instant::now(),
                sequence: 1,
                paused: false,
                navigation_failed: false,
                human: false,
                restarts: self.restarts.clone(),
                agent_key,
                viewer,
                control,
                frame: None,
                mirror: Default::default(),
                assets: None,
                timeout: self.timeout,
            })),
        );
        Ok(response)
    }

    fn maintain(&self, ttl: Duration) {
        let mut leases = self.leases.lock().unwrap();
        let before = leases.len();
        leases.retain(|_, s| match s.try_lock() {
            Ok(mut slot) if slot.last.elapsed() > ttl || slot.worker.is_none() => {
                slot.worker.take();
                false
            }
            _ => true,
        });
        self.expired
            .fetch_add((before - leases.len()) as u64, Ordering::Relaxed);
        let room = leases.len() + self.starting.load(Ordering::Relaxed) < self.capacity;
        drop(leases);
        if room
            && self.spare.lock().unwrap().is_empty()
            && let Ok(worker) = Worker::spawn()
        {
            let leases = self.leases.lock().unwrap();
            if leases.len() + self.starting.load(Ordering::Relaxed) < self.capacity {
                self.spare.lock().unwrap().push(worker);
            }
        }
    }
}

impl Slot {
    fn run(&mut self, cmd: Value) -> Result<Value> {
        self.last = Instant::now();
        let result = self
            .worker
            .as_mut()
            .context("expired session")?
            .execute(cmd, self.timeout);
        if let Err(error) = result {
            self.worker.take();
            self.frame = None;
            self.mirror = Default::default();
            self.assets = None;
            self.sequence += 1;
            self.worker = Some(Worker::spawn()?);
            self.restarts.fetch_add(1, Ordering::Relaxed);
            anyhow::bail!("{error}; worker replaced, state lost, inspect before retrying")
        }
        self.last = Instant::now();
        result
    }

    fn command(&mut self, cmd: Value, human: bool) -> Result<Value> {
        ensure!(self.human == human, "control held by other party");
        ensure!(self.worker.is_some(), "expired session");
        match cmd["op"].as_str() {
            Some("pause" | "resume") => {
                self.paused = cmd["op"] == "pause";
                self.last = Instant::now();
                Ok(json!({"paused":self.paused}))
            }
            Some("frame") => self.frame(),
            Some("act" | "open" | "switch" | "close" | "suspend" | "restore") => {
                ensure!(!self.paused, "session paused");
                self.sequence += 1;
                self.frame = None;
                self.mirror = Default::default();
                let is_action = cmd["op"] == "act";
                let opening = cmd["op"] == "open";
                let result = self.run(cmd)?;
                self.navigation_failed = opening && result.get("error").is_some();
                if result["navigated"] == true || (!is_action && result.get("error").is_none()) {
                    self.assets = None;
                }
                Ok(result)
            }
            _ => self.run(cmd),
        }
    }

    fn mirror(&mut self) -> Result<Arc<Value>> {
        if let Some(view) = self.mirror.upgrade() {
            return Ok(view);
        }
        let mut view = self.run(json!({"op":"mirror"}))?;
        if let (Some(base), Some(prefix)) = (view["base"].take().as_str(), view["prefix"].as_str())
        {
            if self.assets.as_ref().is_none_or(|a| a.prefix != prefix) {
                self.assets = Some(Arc::new(assets::Assets::new(
                    url::Url::parse(base)?,
                    prefix.to_owned(),
                )));
            }
            if let Some(assets) = &self.assets {
                assets.prepare(&mut view["tree"]);
            }
        } else {
            self.assets = None;
            view = json!({"tree":{},"notice":view["error"]});
        }
        if self.navigation_failed {
            view["notice"] = json!("Не удалось открыть страницу. Проверьте ответ open у агента.");
        }
        view["sequence"] = json!(self.sequence);
        let view = Arc::new(view);
        self.mirror = Arc::downgrade(&view);
        Ok(view)
    }

    fn frame(&mut self) -> Result<Value> {
        if let Some(frame) = &self.frame {
            return Ok(frame.clone());
        }
        let mut frame = self.run(json!({"op":"frame"}))?;
        frame["sequence"] = json!(self.sequence);
        if frame.get("nodes").is_none() {
            frame["nodes"] = json!([]);
            frame["notice"] = frame["error"].take();
            frame.as_object_mut().unwrap().remove("error");
        }
        self.frame = Some(frame.clone());
        Ok(frame)
    }
}

fn reply(req: Request, status: u16, value: Value) {
    let _ = req.respond(
        Response::from_string(value.to_string())
            .with_status_code(status)
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
            .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap()),
    );
}

fn header<'a>(req: &'a Request, name: &'static str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}

fn route(mut req: Request, pool: &Pool, authorization: &str) {
    use std::io::Read;
    let path = req.url().to_string();
    let method = req.method().as_str().to_string();
    if path == "/view" && method == "GET" {
        view::html(req);
        return;
    }
    let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
    if let ["asset", id, prefix, index] = parts.as_slice()
        && method == "GET"
    {
        let session = pool.leases.lock().unwrap().get(*id).cloned();
        pool.resources.enqueue(req, session, prefix, index);
        return;
    }
    if let ["live", id] = parts.as_slice()
        && method == "GET"
    {
        let session = pool.leases.lock().unwrap().get(*id).cloned();
        if let Some(slot) = session {
            view::upgrade(req, slot)
        } else {
            reply(req, 404, json!({"error":"unknown session"}))
        }
        return;
    }
    let admin = header(&req, "Authorization") == Some(authorization);
    if !admin && !(method == "POST" && matches!(parts.as_slice(), ["sessions", _])) {
        reply(req, 401, json!({"error":"unauthorized"}));
        return;
    }
    if path == "/metrics" && method == "GET" {
        let active = pool.leases.lock().unwrap().len();
        let warm = pool.spare.lock().unwrap().len();
        reply(
            req,
            200,
            json!({"active":active,"warm":warm,"capacity":pool.capacity,
            "restarts":pool.restarts.load(Ordering::Relaxed),"commands":pool.calls.load(Ordering::Relaxed),"expired":pool.expired.load(Ordering::Relaxed)}),
        );
        return;
    }
    if method == "POST" && path == "/sessions" {
        match pool.create() {
            Ok(v) => reply(req, 201, v),
            Err(e) => reply(req, 503, json!({"error":e.to_string()})),
        }
        return;
    }
    let ["sessions", id] = parts.as_slice() else {
        reply(req, 404, Value::Null);
        return;
    };
    let slot = pool.leases.lock().unwrap().get(*id).cloned();
    let Some(slot) = slot else {
        reply(req, 404, json!({"error":"unknown session"}));
        return;
    };
    if method == "DELETE" {
        slot.lock().unwrap().worker.take();
        pool.leases.lock().unwrap().remove(*id);
        reply(req, 200, json!({"closed":true}));
        return;
    }
    if method != "POST" {
        reply(req, 405, Value::Null);
        return;
    }
    let mut data = vec![];
    if req.as_reader().take(262145).read_to_end(&mut data).is_err() || data.len() > 262144 {
        reply(req, 413, Value::Null);
        return;
    }
    let Ok(cmd) = serde_json::from_slice::<Value>(&data) else {
        reply(req, 400, json!({"error":"invalid JSON"}));
        return;
    };
    if !admin {
        let authorized = header(&req, "Authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|k| k == slot.lock().unwrap().agent_key);
        if !authorized
            || !matches!(
                cmd["op"].as_str(),
                Some(
                    "open" | "tabs" | "switch" | "close" | "snapshot" | "find" | "act" | "extract"
                )
            )
        {
            reply(req, 401, json!({"error":"unauthorized"}));
            return;
        }
    }
    pool.calls.fetch_add(1, Ordering::Relaxed);
    let png = cmd["op"] == "screenshot";
    let result = slot
        .lock()
        .unwrap()
        .command(if png { json!({"op":"frame"}) } else { cmd }, false);
    match result {
        Ok(v) if v.get("error").is_some() => reply(req, 422, v),
        Ok(v) if png => view::png(req, &v),
        Ok(v) => reply(req, 200, v),
        Err(e) => reply(req, 409, json!({"error":e.to_string()})),
    }
}

pub fn serve(
    bind: String,
    token: String,
    capacity: usize,
    ttl: u64,
    timeout: u64,
    config: ClientConfig,
    options: RenderOptions,
) -> Result<()> {
    if std::env::var_os("MAR_INTERNAL_WORKER").is_some() {
        return worker::run(config, options);
    }
    ensure!(
        !token.trim().is_empty() && capacity > 0 && timeout > 0 && ttl > 0,
        "positive capacity, timeout, TTL and token required"
    );
    let server = Arc::new(Server::http(&bind).map_err(|e| anyhow::anyhow!("{e}"))?);
    let pool = Arc::new(Pool {
        resources: assets::Queue::new(capacity, config),
        leases: Default::default(),
        starting: Default::default(),
        spare: Mutex::new(vec![Worker::spawn()?]),
        capacity,
        timeout: Duration::from_secs(timeout),
        calls: AtomicU64::new(0),
        restarts: Default::default(),
        expired: AtomicU64::new(0),
    });
    eprintln!(
        "MAR cloud listening on http://{} (capacity {capacity})",
        server.server_addr()
    );
    for _ in 0..capacity.clamp(4, 64) {
        let (server, pool, auth) = (server.clone(), pool.clone(), format!("Bearer {token}"));
        std::thread::spawn(move || {
            while let Ok(req) = server.recv() {
                route(req, &pool, &auth)
            }
        });
    }
    loop {
        std::thread::sleep(Duration::from_secs(1));
        pool.maintain(Duration::from_secs(ttl));
    }
}
