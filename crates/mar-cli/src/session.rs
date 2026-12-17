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
use std::rc::Rc;
use std::time::{Duration, Instant};
use url::Url;

const MAX_TABS: usize = 8;
const MAX_ACTIONS: usize = 32;
#[derive(Default)]
pub struct Session {
    tabs: BTreeMap<u64, Tab>,
    active: u64,
    generation: u64,
    instance: String,
    profile: stream::Profile,
    suspended: Vec<(u64, String)>,
}
struct Tab {
    page: LivePage,
    url: Url,
    prefix: String,
    revision: u64,
    rows: Rc<[Value]>,
    title: String,
    truncated: bool,
    status: u16,
    cursor: Option<String>,
    action: String,
}

/// Bound variable-size element lists by their actual encoded cost. Allow
/// a single oversized row so that a pagination cursor always advances.
fn bounded_rows<'a>(
    rows: impl Iterator<Item = &'a Value>,
    limit: usize,
    bytes: usize,
) -> (Vec<&'a Value>, bool) {
    let mut result = vec![];
    let mut used = 0;
    for row in rows {
        used += row.to_string().len() + 1;
        if result.len() == limit || (!result.is_empty() && used > bytes) {
            return (result, true);
        }
        result.push(row);
    }
    (result, false)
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
    pub fn isolated() -> Result<Self> {
        let mut salt = [0u8; 6];
        getrandom::fill(&mut salt).map_err(|_| anyhow::anyhow!("entropy unavailable"))?;
        Ok(Self {
            instance: salt.iter().map(|b| format!("{b:02x}")).collect(),
            ..Self::default()
        })
    }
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
            while let Some((id, url)) = self.suspended.last().cloned() {
                self.active = id;
                let result = self.navigate(client, options, Navigation::get(url), false);
                self.active = active;
                result?;
                self.suspended.pop();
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
            "find" => {
                param(cmd, "query")?;
            }
            "snapshot" | "extract" | "act" | "frame" | "mirror" => {}
            _ => bail!("unknown operation"),
        }
        let id = self.active;
        let tab = self.tabs.get_mut(&id).context("open a page first")?;
        tab.page.begin_turn();
        if op == "extract" {
            return tab.extract(cmd);
        }
        if matches!(op, "frame" | "mirror") {
            let mut frame = if op == "mirror" {
                let mut view =
                    crate::mirror::tree(&tab.page.document().borrow(), &tab.rows, &tab.prefix);
                if tab.truncated {
                    view["notice"] =
                        json!("Достигнут лимит рендера. Часть страницы может отсутствовать.");
                } else if tab.rows.len() <= 3
                    && tab.rows.iter().any(|r| {
                        let name = r["name"]
                            .as_str()
                            .unwrap_or("")
                            .trim_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '…'));
                        r["role"] == "progressbar"
                            || name.eq_ignore_ascii_case("loading")
                            || name.to_lowercase() == "загрузка"
                    })
                {
                    view["notice"] = json!(
                        "На странице остался индикатор загрузки. Содержимое не подтверждено."
                    );
                }
                view["base"] = json!(tab.url.as_str());
                view["prefix"] = json!(tab.prefix);
                view["cursor"] = json!(tab.cursor);
                view["revision"] = json!(tab.revision);
                view["action"] = json!(tab.action);
                view["scroll"] = eval(&mut tab.page, "scrollY")?;
                view
            } else {
                tab.frame()?
            };
            frame["active"] = json!(id);
            frame["tabs"]=json!(self.tabs.iter().map(|(id,t)|json!({"id":id,"title":t.title,"origin":t.url.origin().ascii_serialization()})).collect::<Vec<_>>());
            return Ok(frame);
        }
        if op != "act" {
            return tab.snapshot(id, cmd);
        }
        ensure!(options.javascript, "actions disabled by --no-js");
        self.perform(client, options, cmd)
    }

    fn perform(
        &mut self,
        client: &HttpClient,
        options: &RenderOptions,
        cmd: &Value,
    ) -> Result<Value> {
        let id = self.active;
        let tab = self.tabs.get_mut(&id).context("open a page first")?;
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
        let mut last = Value::Null;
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
            last = result;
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
        Ok(tab.delta(id, base, &before, actions.len(), last))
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
                prefix: format!("{}d{}-", self.instance, self.generation),
                revision: 0,
                rows: Rc::default(),
                title: String::new(),
                cursor: None,
                action: "open".into(),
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
    fn extract(&self, cmd: &Value) -> Result<Value> {
        let text = mar_extract::read(
            &self.page.document().borrow(),
            &mar_extract::MarkdownOptions {
                base_url: Some(self.url.clone()),
                ..Default::default()
            },
        )
        .content;
        let offset = cmd["offset"].as_u64().unwrap_or(0) as usize;
        let limit = cmd["limit"].as_u64().unwrap_or(3000).clamp(1, 16000) as usize;
        let mut chars = text.chars().skip(offset);
        let section: String = chars.by_ref().take(limit).collect();
        let next = chars.next().map(|_| offset + limit);
        Ok(json!({"text":section,"next":next,"revision":self.revision}))
    }

    fn delta(&self, id: u64, base: u64, before: &[Value], completed: usize, last: Value) -> Value {
        let old: HashMap<_, _> = before
            .iter()
            .map(|r| (r["ref"].as_str().unwrap_or_default(), r))
            .collect();
        let current: HashMap<_, _> = self
            .rows
            .iter()
            .map(|r| (r["ref"].as_str().unwrap_or_default(), r))
            .collect();
        let changes = self
            .rows
            .iter()
            .filter(|r| old.get(r["ref"].as_str().unwrap_or_default()).copied() != Some(*r));
        let (changed, overflow) = bounded_rows(changes, 12, 2048);
        let removed: Vec<_> = old.keys().filter(|k| !current.contains_key(**k)).collect();
        let reordered = before
            .iter()
            .map(|r| &r["ref"])
            .ne(self.rows.iter().map(|r| &r["ref"]));
        json!({"ok":true,"tab":id,"base":base,"revision":self.revision,"completed":completed,
            "changed":changed,"removed":&removed[..removed.len().min(32)],
            "resync":reordered||overflow||removed.len()>32,"truncated":self.truncated,"last":last})
    }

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
        if rows.as_slice() != self.rows.as_ref() || title != self.title || self.revision == 0 {
            self.revision += 1;
        }
        self.title = title;
        self.rows = rows.into();
        Ok(())
    }
    fn snapshot(&self, id: u64, cmd: &Value) -> Result<Value> {
        let query = cmd["query"].as_str().unwrap_or("").to_lowercase();
        let limit = cmd["limit"].as_u64().unwrap_or(16).clamp(1, 100) as usize;
        let offset = cmd["offset"].as_u64().unwrap_or(0) as usize;
        let full = cmd["full"] == true || !query.is_empty();
        let hits = self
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
        let (rows, more) = bounded_rows(hits, limit, 4096);
        let next = more.then_some(offset.saturating_add(rows.len()));
        Ok(
            json!({"tab":id,"url":self.url.as_str(),"status":self.status,"title":self.title,"revision":self.revision,
            "elements":rows,"next":next,"truncated":self.truncated||self.rows.len()>=10000}),
        )
    }
    fn act(&mut self, action: &Value) -> Result<Value> {
        self.action = param(action, "type")?.chars().take(24).collect();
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
            json!({"nodes":nodes,"action":self.action,"cursor":self.cursor,"prefix":self.prefix,"revision":self.revision}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pagination_advances_past_oversized_rows() {
        let rows = [json!("x".repeat(4096)), json!("more")];
        let (first, more) = bounded_rows(rows.iter(), 16, 4096);
        assert!(more);
        assert_eq!(first.len(), 1);
        let (second, more) = bounded_rows(rows.iter().skip(first.len()), 16, 4096);
        assert!(!more);
        assert_eq!(second, [&rows[1]]);
    }
}
