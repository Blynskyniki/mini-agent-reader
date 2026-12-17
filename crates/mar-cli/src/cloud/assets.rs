//! Only the worker may introduce resource URLs. The viewer can request a
//! numbered resource of its current document, never a URL of its choosing.
use super::{Lease, header, reply};
use anyhow::{Result, ensure};
use mar_net::{ClientConfig, HttpClient};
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
        if url.origin() != self.base.origin()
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
        let re = URL.get_or_init(|| Regex::new(r#"(?i)url\(\s*['"]?([^'")]+)['"]?\s*\)"#).unwrap());
        re.replace_all(css, |c: &regex::Captures<'_>| {
            let path = c[1].trim();
            if path.starts_with("data:image/") || path.starts_with('#') {
                return c[0].to_owned();
            }
            match self.register(base, path, false) {
                Some(i) => format!("url(mar-resource-{i})"),
                None => "none".to_string(),
            }
        })
        .into_owned()
    }
    pub fn prepare(&self, tree: &mut Value) {
        if let Some(nodes) = tree.as_object_mut() {
            for row in nodes.values_mut() {
                for key in ["sheet", "image"] {
                    if let Some(path) = row[key].as_str() {
                        row[key] = json!(self.register(&self.base, path, key == "sheet"));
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
    fn load(&self, i: usize, config: &ClientConfig) -> Result<(String, Vec<u8>)> {
        let (url, sheet) = self
            .urls
            .lock()
            .unwrap()
            .get(i)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("unknown asset"))?;
        let client = self.client.get_or_init(|| {
            let mut cfg = config.clone();
            cfg.keep_raw = true;
            cfg.max_redirects = 0;
            cfg.max_body_bytes = 3 * 1024 * 1024;
            cfg.timeout = Duration::from_secs(8);
            HttpClient::new(cfg)
        });
        let result = client.get_script(url.as_str(), &self.base)?;
        ensure!(
            result.ok() && !result.truncated && result.final_url == url.as_str(),
            "invalid asset"
        );
        let mime = result
            .content_type()
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if sheet {
            ensure!(mime == "text/css", "invalid stylesheet");
            return Ok((mime, self.rewrite(&url, &result.body).into_bytes()));
        }
        let mime = match mime.as_str() {
            "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/svg+xml"
            | "image/avif" | "font/woff" | "font/woff2" | "font/ttf" | "font/otf" => mime,
            "application/font-woff" => "font/woff".into(),
            _ => anyhow::bail!("unsupported resource"),
        };
        Ok((mime, result.raw.unwrap_or_default()))
    }
}

pub(super) fn serve(
    req: Request,
    lease: Option<Lease>,
    prefix: &str,
    index: &str,
    config: &ClientConfig,
) {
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
    match assets.load(i, config) {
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
    fn resolve_relative_to_stylesheet_and_restrict_to_document_origin() {
        let base = Url::parse("https://example.com/dir/index.html").unwrap();
        let assets = Assets::new(base.clone(), "d1-".into());
        let css = base.join("/theme/site.css").unwrap();
        let text = assets.rewrite(
            &css,
            "src:url('fonts/a.woff2');background:url(//other.test/x)",
        );
        assert_eq!(text, "src:url(mar-resource-0);background:none");
        assert_eq!(
            assets.register(&base, "/theme/fonts/a.woff2", false),
            Some(0)
        );
        for url in [
            "https://example.com:8443/x",
            "http://example.com/x",
            "https://u@example.com/x",
            "//other.test/x",
            "javascript:alert(1)",
            "file:///tmp/x",
        ] {
            assert_eq!(assets.register(&base, url, false), None)
        }
    }
}
