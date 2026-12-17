//! Only anonymous, explicitly public CDN responses enter this pool.
//! Rewriting CSS happens after lookup, so resource IDs never cross sessions.
use mar_net::ClientConfig;
use mar_net::assets::{Asset, fetch_public_asset};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Instant;
use url::Url;

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 512;

type Flight = OnceLock<()>;

#[derive(Default)]
struct Store {
    inflight: HashMap<Url, Weak<Flight>>,
    entries: VecDeque<Arc<Asset>>,
    bytes: usize,
    hits: u64,
    misses: u64,
}

#[derive(Default)]
pub(super) struct PublicCache(Mutex<Store>);

impl PublicCache {
    pub fn stats(&self) -> Value {
        let store = self.0.lock().unwrap();
        json!({"entries":store.entries.len(),"bytes":store.bytes,"hits":store.hits,"misses":store.misses})
    }
    fn lookup(&self, url: &Url) -> Option<Arc<Asset>> {
        let mut store = self.0.lock().unwrap();
        let now = Instant::now();
        if let Some(i) = store.entries.iter().position(|v| v.url == *url) {
            let hit = store.entries.remove(i)?;
            if hit.expires.is_some_and(|until| until > now) {
                store.entries.push_back(hit.clone());
                store.hits += 1;
                return Some(hit);
            }
            store.bytes -= hit.bytes.len();
        }
        store.misses += 1;
        None
    }
    fn insert(&self, asset: Arc<Asset>) {
        if asset.expires.is_none_or(|t| t <= Instant::now()) || asset.bytes.len() > MAX_BYTES {
            return;
        }
        let mut store = self.0.lock().unwrap();
        if store.entries.iter().any(|entry| entry.url == asset.url) {
            return;
        }
        while store.bytes + asset.bytes.len() > MAX_BYTES || store.entries.len() >= MAX_ENTRIES {
            if let Some(discard) = store.entries.pop_front() {
                store.bytes -= discard.bytes.len();
            }
        }
        store.bytes += asset.bytes.len();
        store.entries.push_back(asset);
    }
    pub fn get(&self, url: Url, config: &ClientConfig, limit: usize) -> anyhow::Result<Arc<Asset>> {
        config.policy.check(&url)?;
        let request = || fetch_public_asset(url.clone(), config, limit).map_err(anyhow::Error::msg);
        if url.query().is_some() {
            return request().map(Arc::new);
        }
        let asset = self.fetch(url.clone(), request)?;
        anyhow::ensure!(
            asset.bytes.len() <= limit.min(config.max_body_bytes),
            "asset too large"
        );
        Ok(asset)
    }

    fn fetch(
        &self,
        url: Url,
        load: impl Fn() -> anyhow::Result<Asset>,
    ) -> anyhow::Result<Arc<Asset>> {
        // Concurrent requests wait for the first lookup. If the origin marked
        // the response private, each waiter performs its own anonymous fetch.
        let flight = {
            let mut store = self.0.lock().unwrap();
            store.inflight.retain(|_, entry| entry.strong_count() > 0);
            let entry = store.inflight.entry(url.clone()).or_default();
            entry.upgrade().unwrap_or_else(|| {
                let pending = Arc::new(OnceLock::new());
                *entry = Arc::downgrade(&pending);
                pending
            })
        };
        let request = || {
            if let Some(hit) = self.lookup(&url) {
                return Ok(hit);
            }
            let result = Arc::new(load()?);
            if result.url == url {
                self.insert(result.clone());
            }
            Ok(result)
        };
        let mut own = None;
        flight.get_or_init(|| {
            own = Some(request());
        });
        own.unwrap_or_else(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn cache_drops_expired_entries_and_evicts_least_recently_used() {
        let pool = PublicCache::default();
        let asset = |i| {
            Arc::new(Asset {
                url: Url::parse(&format!("https://example.org/{i}")).unwrap(),
                bytes: vec![7; 12],
                content_type: "image/png".into(),
                expires: Some(Instant::now() + Duration::from_secs(30)),
            })
        };
        for i in 0..MAX_ENTRIES {
            pool.insert(asset(i))
        }
        assert!(pool.lookup(&asset(0).url).is_some());
        pool.insert(asset(MAX_ENTRIES));
        assert!(pool.lookup(&asset(1).url).is_none());
        assert_eq!(pool.stats()["bytes"], 12 * MAX_ENTRIES);
        let mut expired = asset(MAX_ENTRIES + 1);
        Arc::get_mut(&mut expired).unwrap().expires = Some(Instant::now());
        pool.insert(expired.clone());
        assert!(pool.lookup(&expired.url).is_none());
    }
}

#[cfg(test)]
mod concurrency_tests {
    use super::*;
    use std::{
        sync::{
            Barrier,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
        time::Duration,
    };
    #[test]
    fn concurrent_public_loads_coalesce_but_private_bytes_never_do() {
        for shared in [true, false] {
            let pool = PublicCache::default();
            let url = Url::parse("https://cdn.example.org/logo.png").unwrap();
            let barrier = Barrier::new(8);
            let loads = AtomicUsize::new(0);
            thread::scope(|s| {
                for _ in 0..8 {
                    s.spawn(|| {
                        barrier.wait();
                        pool.fetch(url.clone(), || {
                            loads.fetch_add(1, Ordering::Relaxed);
                            thread::sleep(Duration::from_millis(5));
                            Ok(Asset {
                                url: url.clone(),
                                bytes: vec![0; 64],
                                content_type: "image/png".into(),
                                expires: shared.then(|| Instant::now() + Duration::from_secs(30)),
                            })
                        })
                        .unwrap();
                    });
                }
            });
            assert_eq!(loads.load(Ordering::Relaxed), if shared { 1 } else { 8 });
        }
    }
}
