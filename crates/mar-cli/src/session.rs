//! A single owner for each QuickJS heap. Both MCP and the cloud worker use
//! this protocol. A reference is valid only for one document generation.
use crate::{
    pipeline::RenderOptions,
    stream::{self, LivePage},
};
use anyhow::{Context, Result, bail, ensure};
use mar_js::Navigation;
use mar_net::HttpClient;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};
use url::Url;

const MAX_TABS: usize = 8;
const MAX_ACTIONS: usize = 32;
#[derive(Default)]
pub struct Session {
    tabs: BTreeMap<u64, Tab>,
    active: u64,
    generation: u64,
    profile: stream::Profile,
    suspended: Vec<(u64, String)>,
}
struct Tab {
    page: LivePage,
    url: Url,
    prefix: String,
    revision: u64,
    rows: Vec<Value>,
    title: String,
    truncated: bool,
    status: u16,
    cursor: Option<String>,
}

fn param<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("{k} required"))
}

fn eval(page: &mut LivePage, expr: &str) -> Result<Value> {
    let raw = page.eval_json(expr).map_err(anyhow::Error::msg)?;
    Ok(serde_json::from_str(&raw)?)
}

impl Session {
    pub fn call(
        &mut self,
        client: &HttpClient,
        options: &RenderOptions,
        cmd: &Value,
    ) -> Result<Value> {
        let op = param(cmd, "op")?;
        if op == "suspend" {
            ensure!(!self.tabs.is_empty(), "no open tabs");
            self.suspended = self
                .tabs
                .iter()
                .map(|(id, t)| (*id, t.url.to_string()))
                .collect();
            self.tabs.clear();
            return Ok(
                json!({"suspended":self.suspended.len(),"restore":"GET reload, JS and unsaved form state will be lost"}),
            );
        }
        if op == "restore" {
            ensure!(!self.suspended.is_empty(), "not suspended");
            let active = self.active;
            for (id, url) in std::mem::take(&mut self.suspended) {
                self.active = id;
                self.navigate(client, options, Navigation::get(url), false)?;
            }
            self.active = active;
            return self.call(client, options, &json!({"op":"snapshot"}));
        }
        ensure!(self.suspended.is_empty(), "suspended; restore first");
        match op {
            "open" => {
                let nav = Navigation::get(param(cmd, "url")?);
                let new = cmd["new_tab"].as_bool().unwrap_or(false) || self.tabs.is_empty();
                ensure!(!new || self.tabs.len() < MAX_TABS, "tab limit");
                self.navigate(client, options, nav, new)?;
            }
            "tabs" => {
                return Ok(
                    json!({"active":self.active,"tabs":self.tabs.iter().map(|(id,t)|json!({"tab":id,"url":t.url.as_str(),"title":t.title})).collect::<Vec<_>>()}),
                );
            }
            "switch" | "close" => {
                let id = cmd["tab"].as_u64().unwrap_or(self.active);
                ensure!(self.tabs.contains_key(&id), "unknown tab");
                if op == "close" {
                    self.tabs.remove(&id);
                    self.profile.tabs.retain(|(tab, _), _| *tab != id);
                    if id == self.active {
                        self.active = self.tabs.keys().next().copied().unwrap_or(0);
                    }
                    return Ok(json!({"closed":id,"active":self.active}));
                }
                self.active = id;
            }
            "snapshot" | "find" | "extract" | "act" | "frame" => {}
            _ => bail!("unknown operation"),
        }
        let id = self.active;
        let tab = self.tabs.get_mut(&id).context("open a page first")?;
        tab.page.begin_turn();
        if op == "extract" {
            let text = mar_extract::read(
                &tab.page.document().borrow(),
                &mar_extract::MarkdownOptions {
                    base_url: Some(tab.url.clone()),
                    ..Default::default()
                },
            )
            .content;
            let offset = cmd["offset"].as_u64().unwrap_or(0) as usize;
            let limit = cmd["limit"].as_u64().unwrap_or(3000).clamp(1, 16000) as usize;
            let mut chars = text.chars().skip(offset);
            let section: String = chars.by_ref().take(limit).collect();
            let next = chars.next().map(|_| offset + limit);
            return Ok(json!({"text":section,"next":next,"revision":tab.revision}));
        }
        if op == "frame" {
            return tab.frame();
        }
        if op != "act" {
            return tab.snapshot(id, cmd);
        }
        if let Some(rev) = cmd.get("revision") {
            ensure!(rev.as_u64() == Some(tab.revision), "STALE_REVISION")
        }
        let actions = cmd["actions"].as_array().context("actions required")?;
        ensure!(
            (1..=MAX_ACTIONS).contains(&actions.len()),
            "expected 1..32 actions"
        );
        let before = tab.rows.clone();
        let base = tab.revision;
        let mut results = vec![];
        for (i, action) in actions.iter().enumerate() {
            let result = match tab.act(action) {
                Ok(v) => v,
                Err(err) => {
                    tab.refresh()?;
                    return Ok(
                        json!({"ok":false,"failed_at":i,"error":err.to_string(),"completed":i,"revision":tab.revision,"hint":"inspect snapshot before retrying"}),
                    );
                }
            };
            results.push(result);
            tab.flush(client, id, &mut self.profile);
            let nav = tab.page.state().borrow_mut().requested_navigation.take();
            if let Some(nav) = nav {
                self.navigate(client, options, nav, false)?;
                let mut out = self.tabs[&id].snapshot(id, cmd)?;
                out["navigated"] = json!(true);
                out["completed"] = json!(i + 1);
                out["remaining"] = json!(actions.len() - i - 1);
                return Ok(out);
            }
            tab.refresh()?;
        }
        let old: HashMap<_, _> = before
            .iter()
            .map(|r| (r["ref"].as_str().unwrap_or_default(), r))
            .collect();
        let current: HashMap<_, _> = tab
            .rows
            .iter()
            .map(|r| (r["ref"].as_str().unwrap_or_default(), r))
            .collect();
        let changed: Vec<_> = tab
            .rows
            .iter()
            .filter(|r| old.get(r["ref"].as_str().unwrap_or_default()).copied() != Some(*r))
            .collect();
        let removed: Vec<_> = old.keys().filter(|k| !current.contains_key(**k)).collect();
        Ok(
            json!({"ok":true,"tab":id,"base":base,"revision":tab.revision,"completed":results.len(),
            "changed":&changed[..changed.len().min(12)],"removed":&removed[..removed.len().min(32)],
            "resync":changed.len()>12||removed.len()>32,"truncated":tab.truncated,"last":results.last()}),
        )
    }

    fn navigate(
        &mut self,
        client: &HttpClient,
        options: &RenderOptions,
        mut nav: Navigation,
        new: bool,
    ) -> Result<()> {
        for _ in 0..6 {
            let id = if new {
                self.generation + 1
            } else {
                self.active
            };
            let loaded = stream::load(client, nav, options, None, Some((&self.profile, id)))?;
            let page = loaded.page.context("page unavailable")?;
            self.generation += 1;
            let mut tab = Tab {
                page,
                url: loaded.url,
                prefix: format!("d{}-", self.generation),
                revision: 0,
                rows: vec![],
                title: String::new(),
                cursor: None,
                status: loaded.status,
                truncated: loaded.truncated,
            };
            tab.flush(client, id, &mut self.profile);
            let next = tab.page.state().borrow_mut().requested_navigation.take();
            if let Some(next) = next {
                nav = next;
                continue;
            }
            tab.page.begin_turn();
            tab.refresh()?;
            if new {
                self.active = self.generation;
            }
            self.tabs.insert(self.active, tab);
            return Ok(());
        }
        bail!("navigation limit")
    }
}

impl Tab {
    fn flush(&self, client: &HttpClient, id: u64, profile: &mut stream::Profile) {
        {
            let state = self.page.state().borrow();
            let origin = self.url.origin().ascii_serialization();
            if profile.local.len() < 64 || profile.local.contains_key(&origin) {
                profile
                    .local
                    .insert(origin.clone(), state.local_storage.clone());
                profile
                    .tabs
                    .insert((id, origin), state.session_storage.clone());
            }
        }
        for raw in self.page.state().borrow_mut().cookie_writes.drain(..) {
            client.apply_script_cookie(self.url.as_str(), &raw);
        }
    }
    fn refresh(&mut self) -> Result<()> {
        let mut rows: Vec<Value> =
            serde_json::from_value(eval(&mut self.page, "__marAgent.snapshot()")?)?;
        for row in &mut rows {
            for key in ["ref", "region"] {
                if let Some(local) = row[key].as_str() {
                    row[key] = json!(format!("{}{local}", self.prefix));
                }
            }
        }
        let title = eval(&mut self.page, "document.title")?
            .as_str()
            .unwrap_or("")
            .chars()
            .take(200)
            .collect::<String>();
        if rows != self.rows || title != self.title || self.revision == 0 {
            self.revision += 1;
        }
        self.title = title;
        self.rows = rows;
        Ok(())
    }
    fn snapshot(&self, id: u64, cmd: &Value) -> Result<Value> {
        let query = cmd["query"].as_str().unwrap_or("").to_lowercase();
        let limit = cmd["limit"].as_u64().unwrap_or(16).clamp(1, 100) as usize;
        let offset = cmd["offset"].as_u64().unwrap_or(0) as usize;
        let full = cmd["full"] == true || !query.is_empty();
        let mut hits = self
            .rows
            .iter()
            .filter(|r| {
                (full
                    || !matches!(
                        r["role"].as_str(),
                        Some("text" | "item" | "image" | "label")
                    ))
                    && cmd["region"]
                        .as_str()
                        .is_none_or(|region| r["region"] == region)
                    && (query.is_empty() || r.to_string().to_lowercase().contains(&query))
            })
            .skip(offset);
        let rows: Vec<_> = hits.by_ref().take(limit).collect();
        let next = hits.next().map(|_| offset + limit);
        Ok(
            json!({"tab":id,"url":self.url.as_str(),"status":self.status,"title":self.title,"revision":self.revision,
            "elements":rows,"next":next,"truncated":self.truncated||self.rows.len()>=10000}),
        )
    }
    fn act(&mut self, action: &Value) -> Result<Value> {
        if action["type"] == "wait" {
            let text = param(action, "text")?;
            let timeout =
                Duration::from_millis(action["timeout_ms"].as_u64().unwrap_or(1000).min(10000));
            let started = Instant::now();
            loop {
                if eval(
                    &mut self.page,
                    &format!("document.body.innerText.includes({})", json!(text)),
                )? == true
                {
                    return Ok(json!({"found":true}));
                }
                ensure!(started.elapsed() < timeout, "condition not met");
                self.page.settle_turn();
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let mut local = action.clone();
        if let Some(r) = action.get("ref") {
            let name = r.as_str().context("invalid ref")?;
            ensure!(self.rows.iter().any(|row| row["ref"] == name), "STALE_REF");
            local["ref"] = json!(name.strip_prefix(&self.prefix).context("STALE_REF")?);
            self.cursor = Some(name.into());
        }
        let result = eval(&mut self.page, &format!("__marAgent.act({local})"))?;
        self.truncated = self.page.settle_turn();
        Ok(result)
    }
    fn frame(&mut self) -> Result<Value> {
        let nodes = eval(&mut self.page, "__marFrame()")?;
        Ok(
            json!({"nodes":nodes,"cursor":self.cursor,"prefix":self.prefix,"revision":self.revision}),
        )
    }
}
