//! HTTP client for tiles and map scripts (src/http-engine.ts). Bodies are kept
//! as sent, not decompressed, so gzip vector tiles are cached as they come.

use crate::config::ServerConfig;
use std::collections::BTreeMap;
use std::time::Duration;

/// Outcome of one request. `code` is 0 when no answer came at all.
#[derive(Debug, Clone, PartialEq)]
pub struct HttpResponse {
    pub code: u16,
    pub response: Vec<u8>,
}

impl HttpResponse {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.response).into_owned()
    }
}

/// Cheap to clone: clones share one connection pool.
#[derive(Clone)]
pub struct HttpEngine {
    client: reqwest::Client,
    user_agent: String,
    /// Milliseconds.
    timeout: u64,
}

impl HttpEngine {
    pub fn new(config: &ServerConfig) -> Result<Self, String> {
        let request = &config.network.request;
        Self::build(&request.user_agent, request.timeout)
    }

    /// A client of its own with another user agent and timeout (milliseconds);
    /// an empty user agent or a zero timeout keeps this client's.
    pub fn tuned(&self, user_agent: &str, timeout: u64) -> Result<Self, String> {
        let user_agent = match user_agent.trim() {
            "" => &self.user_agent,
            given => given,
        };
        let timeout = if timeout == 0 { self.timeout } else { timeout };
        Self::build(user_agent, timeout)
    }

    fn build(user_agent: &str, timeout: u64) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent(user_agent)
            .timeout(Duration::from_millis(timeout))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            client,
            user_agent: user_agent.into(),
            timeout,
        })
    }

    pub async fn get(&self, url: &str, headers: &BTreeMap<String, String>) -> HttpResponse {
        let mut request = self.client.get(url);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let answer = match request.send().await {
            Ok(answer) => answer,
            Err(e) => {
                log::warn!("{url}: {e}");
                return HttpResponse {
                    code: 0,
                    response: Vec::new(),
                };
            }
        };
        let code = answer.status().as_u16();
        match answer.bytes().await {
            Ok(body) => HttpResponse {
                code,
                response: body.to_vec(),
            },
            Err(e) => {
                log::warn!("{url}: {e}");
                HttpResponse {
                    code: 0,
                    response: Vec::new(),
                }
            }
        }
    }
}
