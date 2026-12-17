//! Anonymous Live View requests. Check the addresses handed to the connector,
//! not a separate DNS lookup that could disagree with the actual connection.
use crate::{ClientConfig, Policy, policy::reject_if_private};
use std::time::{Duration, Instant};
use ureq::unversioned::{
    resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
    transport::{DefaultConnector, NextTimeout},
};
use url::Url;

#[derive(Debug)]
struct PublicOnly;

impl Resolver for PublicOnly {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let addresses = DefaultResolver::default().resolve(uri, config, timeout)?;
        for address in addresses.iter() {
            if reject_if_private(address.ip()).is_err() || address.ip().is_multicast() {
                return Err(ureq::Error::HostNotFound);
            }
        }
        Ok(addresses)
    }
}

pub struct Asset {
    pub url: Url,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// Cross-origin requests never inherit the loopback exception of a local fixture.
pub fn public_asset_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && !crate::is_tracker(url.host_str().unwrap_or_default())
        && Policy::default().check(url).is_ok()
}

pub fn fetch_public_asset(
    mut url: Url,
    config: &ClientConfig,
    limit: usize,
) -> Result<Asset, String> {
    // A proxy can resolve a different address from ours. Never bypass it.
    if config.proxy.is_some() || ureq::Proxy::try_from_env().is_some() {
        return Err("CDN resolution unavailable through proxy".into());
    }
    let deadline = Instant::now() + config.timeout.min(Duration::from_secs(8));
    for _ in 0..=config.max_redirects.min(3) {
        if !public_asset_url(&url) {
            return Err("blocked CDN URL".into());
        }
        config.policy.check(&url).map_err(|e| e.to_string())?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("CDN deadline")?;
        // A fresh agent also discards Set-Cookie between redirect hops.
        let settings = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(remaining))
            .user_agent(&config.user_agent)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .tls_config(crate::tls::primary_config(
                config.trust,
                &config.extra_roots,
            ))
            .build();
        let agent = ureq::Agent::with_parts(settings, DefaultConnector::default(), PublicOnly);
        let mut response = agent.get(url.as_str()).call().map_err(|e| e.to_string())?;
        if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let path = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or("missing redirect")?;
            url = url.join(path).map_err(|e| e.to_string())?;
            url.set_fragment(None);
            continue;
        }
        if !response.status().is_success() {
            return Err(format!("asset HTTP {}", response.status()));
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(limit.min(config.max_body_bytes) as u64)
            .read_to_vec()
            .map_err(|e| e.to_string())?;
        return Ok(Asset {
            url,
            content_type,
            bytes,
        });
    }
    Err("CDN redirect limit".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unsafe_hops_before_connecting() {
        for raw in [
            "https://127.0.0.1/x",
            "https://[::ffff:127.0.0.1]/x",
            "https://169.254.169.254/x",
            "https://user@example.com/x",
            "http://cdn.example.com/x",
            "https://cdn.example.com:8443/x",
            "file:///tmp/x",
        ] {
            assert!(!public_asset_url(&Url::parse(raw).unwrap()), "{raw}");
        }
        let mut config = ClientConfig::default();
        config.policy.allow_hosts.push("example.org".into());
        assert!(
            fetch_public_asset(
                Url::parse("https://outside.test/site.css").unwrap(),
                &config,
                1024
            )
            .is_err()
        );
    }
}
