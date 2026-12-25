use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::config::{Config, AGENT_VERSION};
use crate::logs::{LogQueryRequest, LogQueryResult};
use crate::metrics::{HostInfo, MetricsSnapshot};

pub struct ApiClient {
    agent: ureq::Agent,
    base_url: String,
    token: String,
}

#[derive(Serialize)]
struct ReportPayload<'a> {
    host: &'a HostInfo,
    metrics: &'a MetricsSnapshot,
}

#[derive(Deserialize)]
struct QueriesResponse {
    #[serde(default)]
    queries: Vec<LogQueryRequest>,
}

impl ApiClient {
    pub fn new(cfg: &Config) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(15))
            .timeout_write(Duration::from_secs(15))
            .user_agent(&format!("linux-monitor-agent/{}", AGENT_VERSION))
            .build();

        Self {
            agent,
            base_url: cfg.server_url.clone(),
            token: cfg.token.clone(),
        }
    }

    pub fn send_report(
        &self,
        host: &HostInfo,
        metrics: &MetricsSnapshot,
    ) -> Result<Vec<LogQueryRequest>, String> {
        let url = format!("{}/api/agent/report", self.base_url);
        let body = serde_json::to_string(&ReportPayload { host, metrics })
            .map_err(|e| format!("serialize report failed: {}", e))?;

        let resp = self
            .agent
            .post(&url)
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("Content-Type", "application/json")
            .send_string(&body)
            .map_err(format_ureq_err)?;

        let text = resp
            .into_string()
            .map_err(|e| format!("read report response failed: {}", e))?;
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }
        let parsed: QueriesResponse = serde_json::from_str(&text)
            .map_err(|e| format!("parse report response failed: {}", e))?;
        Ok(parsed.queries)
    }

    pub fn poll_queries(&self, host_id: &str) -> Result<Vec<LogQueryRequest>, String> {
        let url = format!("{}/api/agent/poll?host_id={}", self.base_url, host_id);
        let resp = self
            .agent
            .get(&url)
            .set("Authorization", &format!("Bearer {}", self.token))
            .call()
            .map_err(format_ureq_err)?;

        let text = resp
            .into_string()
            .map_err(|e| format!("read poll response failed: {}", e))?;
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }
        let parsed: QueriesResponse = serde_json::from_str(&text)
            .map_err(|e| format!("parse poll response failed: {}", e))?;
        Ok(parsed.queries)
    }

    pub fn send_log_result(&self, result: &LogQueryResult) -> Result<(), String> {
        let url = format!("{}/api/agent/log-result", self.base_url);
        let body = serde_json::to_string(result)
            .map_err(|e| format!("serialize log result failed: {}", e))?;

        self.agent
            .post(&url)
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("Content-Type", "application/json")
            .send_string(&body)
            .map_err(format_ureq_err)?;
        Ok(())
    }
}

fn format_ureq_err(err: ureq::Error) -> String {
    match err {
        ureq::Error::Status(code, resp) => {
            let body = resp.into_string().unwrap_or_default();
            format!("HTTP {} {}", code, body.trim())
        }
        ureq::Error::Transport(t) => format!("network error: {}", t),
    }
}
