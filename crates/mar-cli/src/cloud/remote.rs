//! Only a fixed operator-supplied session endpoint may receive the session key.
//! Page content and tool arguments cannot change the destination.
use anyhow::{Result, bail, ensure};
use serde_json::Value;
use url::Url;

pub struct Remote {
    endpoint: String,
    token: String,
    agent: ureq::Agent,
}
impl Remote {
    pub fn connect(endpoint: String) -> Result<Self> {
        let url = Url::parse(&endpoint)?;
        ensure!(
            url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))),
            "session URL requires HTTPS outside loopback"
        );
        ensure!(
            url.path().starts_with("/sessions/")
                && url.path().len() > 10
                && url.query().is_none()
                && url.fragment().is_none(),
            "expected a session endpoint"
        );
        let token = std::env::var("MAR_SESSION_KEY")?;
        let config = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(std::time::Duration::from_secs(45)))
            .build();
        Ok(Self {
            endpoint,
            token,
            agent: config.into(),
        })
    }
    pub fn send(&self, cmd: &Value) -> Result<Value> {
        let mut response = self
            .agent
            .post(&self.endpoint)
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Content-Type", "application/json")
            .send(cmd.to_string())?;
        let status = response.status();
        let reply: Value = serde_json::from_str(
            &response
                .body_mut()
                .with_config()
                .limit(512 * 1024)
                .read_to_string()?,
        )?;
        if !status.is_success() && reply["ok"] != false {
            bail!("HTTP {status}: {}", reply["error"])
        }
        Ok(reply)
    }
}
