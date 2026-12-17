//! Streaming navigation. Parsing stops at classic scripts. Deferred resources
//! download in parallel and execute in source order after parsing.
use crate::pipeline::RenderOptions;
use anyhow::{Result, bail, ensure};
use mar_dom::{Document, LocalName, NodeId, parser::StreamParser};
use mar_js::{Navigation, Page};
use mar_net::{DocumentChunk, HttpClient, PageNetwork};
use serde_json::{Value, json};
use std::io::Write;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use url::Url;

use std::collections::HashMap;
pub type Storage = HashMap<String, String>;
#[derive(Default)]
pub struct Profile {
    pub local: HashMap<String, Storage>,
    pub tabs: HashMap<(u64, String), Storage>,
}

pub type LivePage = Page<PageNetwork>;
pub struct Loaded {
    pub page: Option<LivePage>,
    pub url: Url,
    pub status: u16,
    pub truncated: bool,
    pub markdown: Option<String>,
}

fn markdown(doc: &Document, url: &Url, limit: Option<usize>) -> String {
    mar_extract::read(
        doc,
        &mar_extract::MarkdownOptions {
            base_url: Some(url.clone()),
            max_chars: limit,
            ..Default::default()
        },
    )
    .content
}

pub fn print(client: &HttpClient, url: String, options: &RenderOptions) -> Result<()> {
    let mut out = std::io::stdout().lock();
    let mut emit = |v: Value| -> Result<()> {
        writeln!(out, "{v}")?;
        out.flush()?;
        Ok(())
    };
    let loaded = load(client, Navigation::get(url), options, Some(&mut emit), None)?;
    emit(
        json!({"event":"final","url":loaded.url.as_str(),"status":loaded.status,"truncated":loaded.truncated,"markdown":loaded.markdown}),
    )
}

// Script discovery must not turn synchronous after the first eight URLs.
// A navigation owns its queue. Each request still observes the page policy,
// cookie jar and deadline. Results are consumed in document order.
type Download = Box<dyn FnOnce() + Send>;

struct Downloads {
    send: mpsc::Sender<Download>,
    pending: Arc<Mutex<Receiver<Download>>>,
    workers: usize,
}

impl Downloads {
    fn new() -> Self {
        let (send, receive) = mpsc::channel();
        Self {
            send,
            pending: Arc::new(Mutex::new(receive)),
            workers: 0,
        }
    }

    fn submit(&mut self, job: Download) -> Result<()> {
        if self.workers < 8 {
            let pending = self.pending.clone();
            let worker = std::thread::Builder::new().spawn(move || {
                loop {
                    let request = pending.lock().unwrap().recv();
                    let Ok(download) = request else { break };
                    download();
                }
            });
            match worker {
                Ok(_) => self.workers += 1,
                Err(error) if self.workers == 0 => return Err(error.into()),
                Err(_) => {}
            }
        }
        self.send
            .send(job)
            .map_err(|_| anyhow::anyhow!("download queue closed"))
    }
}

struct Script {
    id: NodeId,
    module: bool,
    origin: String,
    source: Receiver<Option<String>>,
}

struct Loader<'a> {
    client: HttpClient,
    options: &'a RenderOptions,
    url: Url,
    deadline: Instant,
    profile: Option<(&'a Profile, u64)>,
    styles: HashMap<String, String>,
    downloads: Downloads,
    external: usize,
    page: Option<LivePage>,
    deferred: Vec<Script>,
    asynchronous: Vec<Script>,
    limited: bool,
}

impl Loader<'_> {
    fn runtime(&mut self, doc: &mut Document) -> Result<&mut LivePage> {
        if let Some(page) = &mut self.page {
            std::mem::swap(doc, &mut page.document().borrow_mut());
        } else {
            let net = PageNetwork::new(self.client.clone(), &self.url);
            let mut limits = self.options.limits.clone();
            limits.wall_ms = self
                .deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .max(100) as u64;
            let mut page = Page::with_document(std::mem::take(doc), self.url.clone(), limits, net)?;
            {
                let mut s = page.state().borrow_mut();
                if let Some((profile, id)) = self.profile {
                    let origin = self.url.origin().ascii_serialization();
                    s.local_storage = profile.local.get(&origin).cloned().unwrap_or_default();
                    s.session_storage =
                        profile.tabs.get(&(id, origin)).cloned().unwrap_or_default();
                }
                s.cookies = self.client.cookies_for(self.url.as_str());
                s.user_agent = self.client.config().user_agent.clone();
            }
            if self.profile.is_some() && self.options.external_scripts {
                external_styles(
                    &mut page,
                    &self.client,
                    &self.url,
                    self.deadline,
                    &mut self.styles,
                )?;
            }
            page.enable_layout().map_err(anyhow::Error::msg)?;
            if self.profile.is_some() {
                page.eval_script(include_str!("agent.js"), "mar:agent");
            }
            self.page = Some(page);
        }
        Ok(self.page.as_mut().expect("installed above"))
    }

    fn execute(&mut self, doc: &mut Document, script: Script) -> Result<()> {
        let Ok(source) = script
            .source
            .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
        else {
            self.limited = true;
            return Ok(());
        };
        let Some(source) = source else { return Ok(()) };
        let page = self.runtime(doc)?;
        page.parser_script(script.id, &source, &script.origin, script.module);
        std::mem::swap(doc, &mut page.document().borrow_mut());
        Ok(())
    }

    fn discover(&mut self, doc: &mut Document, id: NodeId) -> Result<()> {
        if Instant::now() >= self.deadline {
            self.limited = true;
            return Ok(());
        }
        if !self.options.javascript {
            return Ok(());
        }
        let Some(el) = doc.element(id) else {
            return Ok(());
        };
        let attr = |name: &str| el.attr(&LocalName::from(name));
        let ty = attr("type").unwrap_or("").trim().to_ascii_lowercase();
        let module = ty == "module";
        if !matches!(
            ty.as_str(),
            "" | "module" | "application/javascript" | "text/javascript"
        ) || attr("nomodule").is_some()
        {
            return Ok(());
        }
        let src = attr("src");
        let asynchronous = attr("async").is_some() && (src.is_some() || module);
        let defer = module || (src.is_some() && attr("defer").is_some());
        let (tx, source) = mpsc::channel();
        let mut origin = self.url.to_string();
        if let Some(src) = src {
            if !self.options.external_scripts || self.external >= self.options.max_external_scripts
            {
                return Ok(());
            }
            let Ok(url) = self.url.join(src) else {
                return Ok(());
            };
            let host = url.host_str().unwrap_or_default();
            if !mar_net::same_site(host, self.url.host_str().unwrap_or_default())
                && mar_net::is_tracker(host)
            {
                return Ok(());
            }
            self.external += 1;
            origin = url.to_string();
            let client = self.client.clone();
            let base = self.url.clone();
            let deadline = self.deadline;
            self.downloads.submit(Box::new(move || {
                if Instant::now() >= deadline {
                    return;
                }
                let result = client
                    .get_script(url.as_str(), &base)
                    .ok()
                    .filter(|r| r.ok())
                    .map(|r| r.body);
                let _ = tx.send(result);
            }))?;
        } else {
            let _ = tx.send(Some(doc.text_content(id)));
            if module {
                origin.push_str(&format!("#inline-{}", id.as_u32()));
            }
        }
        let script = Script {
            id,
            module,
            origin,
            source,
        };
        if asynchronous {
            self.asynchronous.push(script)
        } else if defer {
            self.deferred.push(script)
        } else {
            self.execute(doc, script)?
        }
        Ok(())
    }

    fn ready_async(&mut self, doc: &mut Document) -> Result<()> {
        let mut i = 0;
        while i < self.asynchronous.len() {
            let script = &self.asynchronous[i];
            match script.source.try_recv() {
                Ok(Some(source)) => {
                    let script = self.asynchronous.remove(i);
                    let page = self.runtime(doc)?;
                    page.parser_script(script.id, &source, &script.origin, script.module);
                    std::mem::swap(doc, &mut page.document().borrow_mut());
                }
                Err(mpsc::TryRecvError::Empty) => i += 1,
                _ => {
                    self.asynchronous.remove(i);
                }
            }
        }
        Ok(())
    }
}

pub fn load(
    client: &HttpClient,
    nav: Navigation,
    options: &RenderOptions,
    mut emit: Option<&mut dyn FnMut(Value) -> Result<()>>,
    profile: Option<(&Profile, u64)>,
) -> Result<Loaded> {
    let deadline = Instant::now() + Duration::from_millis(options.limits.wall_ms);
    let rx = client.stream_document(nav);
    let receive = || {
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| anyhow::anyhow!("document deadline or disconnect"))
    };
    let (url, status, content_type) = match receive()? {
        DocumentChunk::Start {
            url,
            status,
            content_type,
        } => (Url::parse(&url)?, status, content_type.to_ascii_lowercase()),
        DocumentChunk::Error(e) => bail!(e),
        _ => bail!("missing document headers"),
    };
    ensure!(
        content_type.is_empty()
            || content_type.starts_with("text/html")
            || content_type.starts_with("application/xhtml+xml"),
        "expected HTML, got {content_type}"
    );
    if let Some(send) = &mut emit {
        send(json!({"event":"headers","status":status,"url":url.as_str()}))?;
    }
    let mut loader = Loader {
        client: client.for_page(),
        url,
        deadline,
        options,
        profile,
        styles: Default::default(),
        downloads: Downloads::new(),
        external: 0,
        page: None,
        deferred: vec![],
        asynchronous: vec![],
        limited: false,
    };
    let parser = StreamParser::default();
    let mut prefix = vec![];
    let mut decoder = None;
    let mut next_preview = 0;
    let mut total = 0;
    loop {
        let last = match receive()? {
            DocumentChunk::Bytes(bytes) => {
                prefix.extend(bytes);
                false
            }
            DocumentChunk::End { truncated } => {
                loader.limited |= truncated;
                true
            }
            DocumentChunk::Error(e) => bail!(e),
            _ => bail!("unexpected document headers"),
        };
        if decoder.is_none() {
            if !last
                && prefix.len() < 1024
                && (!content_type.contains("charset=") || prefix.len() < 3)
            {
                continue;
            }
            decoder = Some(mar_net::sniff_charset(&prefix, &content_type).new_decoder());
        }
        let decoder = decoder.as_mut().unwrap();
        let mut text = String::with_capacity(
            decoder
                .max_utf8_buffer_length(prefix.len())
                .unwrap_or_default(),
        );
        let (result, _, _) = decoder.decode_to_string(&prefix, &mut text, last);
        ensure!(
            result == encoding_rs::CoderResult::InputEmpty,
            "decoder buffer exceeded"
        );
        prefix.clear();
        total += text.len();
        parser.push(&text);
        loop {
            let script = parser.advance();
            let mut doc = parser.arena();
            if let Some(send) = &mut emit
                && total >= next_preview
                && doc.body().is_some()
            {
                let preview = markdown(&doc, &loader.url, Some(4096));
                if !preview.is_empty() {
                    send(json!({"event":"preview","markdown":preview}))?;
                }
                next_preview = total.saturating_mul(2).max(2048);
            }
            loader.ready_async(&mut doc)?;
            let Some(id) = script else { break };
            loader.discover(&mut doc, id)?;
        }
        if last {
            break;
        }
    }
    let mut doc = parser.finish();
    // A parser-blocking script can initialize QuickJS before later stylesheet links exist.
    if profile.is_some()
        && options.external_scripts
        && loader.page.is_some()
        && Instant::now() < deadline
    {
        let client = loader.client.clone();
        let base = loader.url.clone();
        let mut styles = std::mem::take(&mut loader.styles);
        let page = loader.runtime(&mut doc)?;
        external_styles(page, &client, &base, deadline, &mut styles)?;
        std::mem::swap(&mut doc, &mut page.document().borrow_mut());
    }
    if !loader.deferred.is_empty() || !loader.asynchronous.is_empty() {
        let page = loader.runtime(&mut doc)?;
        page.state().borrow_mut().ready_state = "interactive";
        std::mem::swap(&mut doc, &mut page.document().borrow_mut());
    }
    for script in std::mem::take(&mut loader.deferred) {
        loader.execute(&mut doc, script)?;
    }
    for script in std::mem::take(&mut loader.asynchronous) {
        loader.execute(&mut doc, script)?;
    }
    let interactive = profile.is_some();
    if interactive || loader.page.is_some() {
        let page = loader.runtime(&mut doc)?;
        let limited = page.document_ready();
        page.state().borrow_mut().limits.wall_ms = options.limits.wall_ms;
        loader.limited |= limited;
    }
    let output = if interactive {
        None
    } else if let Some(page) = &loader.page {
        Some(markdown(&page.document().borrow(), &loader.url, None))
    } else {
        Some(markdown(&doc, &loader.url, None))
    };
    Ok(Loaded {
        url: loader.url,
        status,
        page: loader.page,
        truncated: loader.limited,
        markdown: output,
    })
}

/// Fetch only same-origin sheets so the page cannot read arbitrary
/// cross-origin response bodies through the style bridge.
fn external_styles(
    page: &mut LivePage,
    client: &HttpClient,
    base: &Url,
    deadline: Instant,
    sheets: &mut HashMap<String, String>,
) -> Result<()> {
    let doc = page.document().borrow();
    let previous = sheets.len();
    let mut remaining = 1024 * 1024 - sheets.values().map(String::len).sum::<usize>();
    let urls = mar_dom::query_selector_all(&doc, doc.root(), "link[rel=stylesheet][href]")
        .unwrap_or_default();
    for id in urls.into_iter().take(6) {
        if Instant::now() >= deadline {
            break;
        }
        let Some(href) = doc
            .element(id)
            .and_then(|el| el.attr(&LocalName::from("href")))
        else {
            continue;
        };
        let Ok(url) = base.join(href) else { continue };
        if url.origin() != base.origin() || sheets.contains_key(href) {
            continue;
        }
        if let Ok(body) = client.get_script(url.as_str(), base)
            && body.ok()
            && body.content_type().starts_with("text/css")
            && body.body.len() <= remaining
        {
            remaining -= body.body.len();
            sheets.insert(href.to_owned(), body.body);
        }
    }
    drop(doc);
    if sheets.len() != previous {
        page.eval_json(&format!(
            "(globalThis.__marExternal={},true)",
            serde_json::to_string(sheets)?
        ))
        .map_err(anyhow::Error::msg)?;
    }
    Ok(())
}
