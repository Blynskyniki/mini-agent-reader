//! Only the worker may introduce resource URLs. The viewer can request a
//! numbered resource of its current document, never a URL of its choosing.
use super::{Lease, header, reply};
use anyhow::{Result, ensure};
use mar_net::{ClientConfig, HttpClient, assets::public_asset_url};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tiny_http::{Header, Request, Response};
use url::Url;

pub(super) struct Assets {
    pub prefix: String,
    base: Url,
    urls: Mutex<Vec<(Url, bool)>>,
    client: OnceLock<HttpClient>,
}
impl Assets {
    pub fn new(base: Url, prefix: String) -> Self {
        Self {
            prefix,
            base,
            urls: Mutex::default(),
            client: OnceLock::new(),
        }
    }
    fn register(&self, base: &Url, path: &str, sheet: bool) -> Option<usize> {
        if path.trim().is_empty() || path.len() > 4096 {
            return None;
        }
        let mut url = base.join(path).ok()?;
        if ((url.origin() != self.base.origin() || base.origin() != self.base.origin())
            && !public_asset_url(&url))
            || !url.username().is_empty()
            || url.password().is_some()
            || !matches!(url.scheme(), "http" | "https")
        {
            return None;
        }
        url.set_fragment(None);
        let mut urls = self.urls.lock().unwrap();
        let entry = (url, sheet);
        if let Some(i) = urls.iter().position(|v| v == &entry) {
            return Some(i);
        }
        if urls.len() >= 256 {
            return None;
        }
        urls.push(entry);
        Some(urls.len() - 1)
    }
    // A convenience rewrite for ordinary CSS references. The iframe's CSP
    // independently denies any network loads, including CSS the parser misses.
    fn rewrite(&self, base: &Url, css: &str) -> String {
        static URL: OnceLock<Regex> = OnceLock::new();
        let re = URL.get_or_init(|| {
            Regex::new(concat!(
                r#"(?i)@import\s+(?:url\(\s*)?['"]?([^'")\s;]+)['"]?\s*\)?\s*([^;{}]*);"#,
                r#"|url\(\s*['"]?([^'")]+)['"]?\s*\)"#
            ))
            .unwrap()
        });
        re.replace_all(css, |c: &regex::Captures<'_>| {
            if let Some(import) = c.get(1) {
                return self
                    .register(base, import.as_str(), true)
                    .map(|i| format!("@import mar-sheet-{i} {};", c[2].trim()))
                    .unwrap_or_default();
            }
            let path = c[3].trim();
            if path.starts_with("data:image/")
                || path.starts_with("data:font/")
                || path.starts_with('#')
            {
                return c[0].to_owned();
            }
            self.register(base, path, false)
                .map(|i| format!("url(mar-resource-{i})"))
                .unwrap_or_else(|| "none".into())
        })
        .into_owned()
    }
    fn candidates(&self, text: &str) -> Vec<Value> {
        // Commas inside inline data URLs are not candidate separators.
        if text.to_ascii_lowercase().contains("data:") {
            return Vec::new();
        }
        text.split(',')
            .take(12)
            .filter_map(|entry| {
                let mut fields = entry.split_whitespace();
                let url = fields.next()?;
                let descriptor = fields.next().unwrap_or("1x");
                let num = descriptor.strip_suffix(['w', 'x'])?.parse::<f32>().ok()?;
                if !num.is_finite() || num <= 0. || fields.next().is_some() {
                    return None;
                }
                Some(json!([self.register(&self.base, url, false)?, descriptor]))
            })
            .collect()
    }
    pub fn prepare(&self, tree: &mut Value) {
        if let Some(nodes) = tree.as_object_mut() {
            for row in nodes.values_mut() {
                if let Some(set) = row["candidates"].as_str() {
                    row["candidates"] = json!(self.candidates(set));
                }
                for key in ["sheet", "image"] {
                    if let Some(path) = row[key].as_str() {
                        if key == "image" && path.starts_with("data:image/") {
                            row["embedded"] = row[key].take();
                        } else {
                            let index = self.register(&self.base, path, key == "sheet");
                            row[key] = json!(index);
                        }
                    }
                }
                if let Some(css) = row["css"].as_str() {
                    row["css"] = json!(self.rewrite(&self.base, css));
                }
                if let Some(css) = row["attrs"]["style"].as_str() {
                    row["attrs"]["style"] = json!(self.rewrite(&self.base, css));
                }
            }
        }
    }
    fn load(
        &self,
        i: usize,
        config: &ClientConfig,
        cache: &super::cache::PublicCache,
    ) -> Result<(String, Vec<u8>)> {
        let (url, sheet) = self
            .urls
            .lock()
            .unwrap()
            .get(i)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("unknown asset"))?;
        const MAX_BYTES: usize = 3 * 1024 * 1024;
        let (url, content_type, bytes) = if url.origin() != self.base.origin() {
            let asset = cache.get(url, config, MAX_BYTES)?;
            (
                asset.url.clone(),
                asset.content_type.clone(),
                asset.bytes.clone(),
            )
        } else {
            let client = self.client.get_or_init(|| {
                let mut cfg = config.clone();
                cfg.keep_raw = true;
                cfg.max_redirects = 0;
                cfg.max_body_bytes = MAX_BYTES.min(config.max_body_bytes);
                cfg.timeout = Duration::from_secs(8).min(config.timeout);
                HttpClient::new(cfg)
            });
            let result = client.get_script(url.as_str(), &self.base)?;
            ensure!(
                result.ok() && !result.truncated && result.final_url == url.as_str(),
                "invalid asset"
            );
            (
                url,
                result.content_type().to_owned(),
                result.raw.unwrap_or_default(),
            )
        };
        let mime = content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if sheet {
            ensure!(mime == "text/css", "invalid stylesheet");
            return Ok((
                mime,
                self.rewrite(&url, &mar_net::decode_body(&bytes, &content_type).0)
                    .into_bytes(),
            ));
        }
        let mime = match mime.as_str() {
            "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/svg+xml"
            | "image/avif" | "font/woff" | "font/woff2" | "font/ttf" | "font/otf" => mime,
            "application/font-woff" => "font/woff".into(),
            _ => anyhow::bail!("unsupported resource"),
        };
        Ok((mime, bytes))
    }
}

// Slow image origins must not occupy the HTTP command handlers.
type Job = (Request, Arc<Assets>, usize);
pub(super) struct Queue(
    std::sync::mpsc::SyncSender<Job>,
    Arc<super::cache::PublicCache>,
);
impl Queue {
    pub fn stats(&self) -> Value {
        self.1.stats()
    }
    pub fn new(capacity: usize, config: ClientConfig) -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Job>(128);
        let rx = Arc::new(Mutex::new(rx));
        let config = Arc::new(config);
        let pool = Arc::new(super::cache::PublicCache::default());
        for _ in 0..capacity.clamp(4, 16) {
            let cache = pool.clone();
            let (rx, cfg) = (rx.clone(), config.clone());
            std::thread::spawn(move || {
                loop {
                    let job = rx.lock().unwrap().recv();
                    let Ok((req, assets, index)) = job else { break };
                    serve(req, &assets, index, &cfg, &cache)
                }
            });
        }
        Self(tx, pool)
    }
    pub fn enqueue(&self, req: Request, lease: Option<Lease>, prefix: &str, index: &str) {
        let key = header(&req, "Authorization").and_then(|v| v.strip_prefix("Bearer "));
        let catalog = lease.and_then(|lease| {
            let slot = lease.lock().unwrap();
            if slot.worker.is_none() || !(key == Some(&slot.control) || key == Some(&slot.viewer)) {
                return None;
            }
            slot.assets
                .as_ref()
                .filter(|a| a.prefix == prefix)
                .map(Arc::clone)
        });
        let (Some(assets), Ok(i)) = (catalog, index.parse()) else {
            reply(req, 404, Value::Null);
            return;
        };
        if let Err(
            std::sync::mpsc::TrySendError::Full((req, _, _))
            | std::sync::mpsc::TrySendError::Disconnected((req, _, _)),
        ) = self.0.try_send((req, assets, i))
        {
            reply(req, 503, Value::Null)
        }
    }
}

fn serve(
    req: Request,
    assets: &Assets,
    i: usize,
    config: &ClientConfig,
    cache: &super::cache::PublicCache,
) {
    match assets.load(i, config, cache) {
        Ok((mime, bytes)) => {
            let _ = req.respond(
                Response::from_data(bytes)
                    .with_header(
                        Header::from_bytes("Content-Type", "application/octet-stream").unwrap(),
                    )
                    .with_header(Header::from_bytes("X-Mar-Type", mime).unwrap())
                    .with_header(Header::from_bytes("X-Content-Type-Options", "nosniff").unwrap())
                    .with_header(Header::from_bytes("Cache-Control", "private, no-store").unwrap()),
            );
        }
        Err(_) => reply(req, 404, Value::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_and_responsive_sources_are_numbered_and_scoped() {
        let base = Url::parse("https://example.com/").unwrap();
        let assets = Assets::new(base.clone(), "d1-".into());
        let css = base.join("https://static.example.org/v1/main.css").unwrap();
        let result=assets.rewrite(&css,r#"@import "base.css"; @import url('screen.css') screen; .foo{background:url('../a.png')}"#);
        assert!(result.contains("@import mar-sheet-0 ;"));
        assert!(result.contains("@import mar-sheet-1 screen;"));
        assert_eq!(
            assets.register(&base, "https://static.example.org/a.png", false),
            Some(2)
        );
        let candidates =
            assets.candidates("a.png 1x, //cdn.example.org/b.jpg 2x, http://other.test/img 3x");
        assert_eq!(candidates, vec![json!([3, "1x"]), json!([4, "2x"])]);
        let mut tree =
            json!({"e1":{"image":"/logo.svg","candidates":"small.jpg 320w, big.jpg 900w"}});
        assets.prepare(&mut tree);
        assert!(!tree.to_string().contains(".jpg") && !tree.to_string().contains(".svg"));
    }

    #[test]
    fn resolves_public_cdn_references_but_rejects_unsafe_targets() {
        let base = Url::parse("https://example.com/dir/index.html").unwrap();
        let assets = Assets::new(base.clone(), "d1-".into());
        let css = base.join("/theme/site.css").unwrap();
        let text = assets.rewrite(
            &css,
            "src:url('fonts/a.woff2');background:url(//other.test/x)",
        );
        assert_eq!(
            text,
            "src:url(mar-resource-0);background:url(mar-resource-1)"
        );
        assert_eq!(
            assets.register(&base, "/theme/fonts/a.woff2", false),
            Some(0)
        );
        for url in [
            "https://example.com:8443/x",
            "http://example.com/x",
            "https://u@example.com/x",
            "//127.0.0.1/x",
            "//localhost/x",
            "https://[::1]/x",
            "https://other.test:8443/x",
            "javascript:alert(1)",
            "file:///tmp/x",
        ] {
            assert_eq!(assets.register(&base, url, false), None)
        }
    }
}
