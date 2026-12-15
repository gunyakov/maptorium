//! HTTP client for tiles and map scripts (src/http-engine.ts). Bodies are kept
//! as sent, not decompressed, so gzip vector tiles are cached as they come.
//! Requests go through the server's proxy, if it has one (see proxy.rs).

use crate::config::ServerConfig;
use crate::proxy::{Proxy, Tor};
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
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

/// Cheap to clone: clones share one client, so a proxy change reaches all of them.
#[derive(Clone)]
pub struct HttpEngine {
    current: Arc<RwLock<Client>>,
}

/// One reqwest client and what it was built with.
#[derive(Clone)]
struct Client {
    client: reqwest::Client,
    user_agent: String,
    /// Milliseconds.
    timeout: u64,
    proxy: Option<Proxy>,
    /// Asked for a new exit when a source answers 403.
    tor: Option<Arc<Tor>>,
}

impl HttpEngine {
    pub fn new(config: &ServerConfig) -> Result<Self, String> {
        let request = &config.network.request;
        let settings = &config.network.proxy;
        let proxy = settings
            .proxy()
            .map_err(|e| format!("server.json, network.proxy: {e}"))?;
        let tor = settings.tor().map(Arc::new);
        Client::build(&request.user_agent, request.timeout, proxy, tor).map(Self::of)
    }

    fn of(client: Client) -> Self {
        Self {
            current: Arc::new(RwLock::new(client)),
        }
    }

    fn client(&self) -> Client {
        self.current.read().expect("http client lock").clone()
    }

    /// Requests from now on go through `proxy` (none: straight), Tor asked on a 403
    /// when `tor` is given. Clients made by [`Self::tuned`] keep theirs.
    pub fn set_proxy(&self, proxy: Option<Proxy>, tor: Option<Tor>) -> Result<(), String> {
        let now = self.client();
        let next = Client::build(&now.user_agent, now.timeout, proxy, tor.map(Arc::new))?;
        *self.current.write().expect("http client lock") = next;
        Ok(())
    }

    /// A client of its own with another user agent, timeout (milliseconds)
    /// and proxy; an empty user agent, a zero timeout or no proxy keeps this
    /// client's.
    pub fn tuned(
        &self,
        user_agent: &str,
        timeout: u64,
        proxy: Option<&Proxy>,
    ) -> Result<Self, String> {
        let now = self.client();
        let user_agent = match user_agent.trim() {
            "" => now.user_agent.as_str(),
            given => given,
        };
        let timeout = if timeout == 0 { now.timeout } else { timeout };
        let (proxy, tor) = match proxy {
            Some(own) => (Some(own.clone()), None),
            None => (now.proxy.clone(), now.tor.clone()),
        };
        Client::build(user_agent, timeout, proxy, tor).map(Self::of)
    }

    pub async fn get(&self, url: &str, headers: &BTreeMap<String, String>) -> HttpResponse {
        let now = self.client();
        let mut request = now.client.get(url);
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
        if code == 403
            && let Some(tor) = &now.tor
        {
            tor.new_identity().await;
        }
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

impl Client {
    fn build(
        user_agent: &str,
        timeout: u64,
        proxy: Option<Proxy>,
        tor: Option<Arc<Tor>>,
    ) -> Result<Self, String> {
        let builder = || {
            let builder = reqwest::Client::builder()
                .user_agent(user_agent)
                .timeout(Duration::from_millis(timeout));
            match &proxy {
                Some(proxy) => builder.proxy(proxy.reqwest()),
                None => builder,
            }
        };
        // The system's CA certificates first; a system without any (no
        // ca-certificates package) gets Mozilla's list built into the program.
        let client = match builder().build() {
            Ok(client) => client,
            Err(system) => {
                log::warn!("no system CA certificates ({system}); using the built-in list");
                builder()
                    .tls_certs_only(mozilla_roots())
                    .build()
                    .map_err(|e| e.to_string())?
            }
        };
        Ok(Self {
            client,
            user_agent: user_agent.into(),
            timeout,
            proxy,
            tor,
        })
    }
}

fn mozilla_roots() -> Vec<reqwest::Certificate> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|der| reqwest::Certificate::from_der(der).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::tests::settings;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[test]
    fn a_client_is_made() {
        assert!(HttpEngine::new(&ServerConfig::default()).is_ok());
    }

    /// A system without CA certificates (no ca-certificates package, as in
    /// an rpm build root) still gets a client: [`a_client_is_made`] runs in
    /// a child process that sees no certificates.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_client_is_made_without_system_certificates() {
        let empty = std::env::temp_dir().join(format!("maptorium-no-certs-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&empty).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "http_engine::tests::a_client_is_made",
                "--test-threads=1",
            ])
            .env("SSL_CERT_FILE", empty.join("none.pem"))
            .env("SSL_CERT_DIR", &empty)
            .output()
            .unwrap();
        std::fs::remove_dir_all(&empty).unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        assert!(out.contains("1 passed"), "{out}");
    }

    /// An HTTP proxy that answers each request with `status` and hands back
    /// the request lines it got.
    async fn fake_proxy(
        status: &'static str,
    ) -> (u16, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (seen, lines) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut first = String::new();
                stream.read_line(&mut first).await.unwrap();
                let mut header = String::new();
                while stream.read_line(&mut header).await.unwrap() > 2 {
                    header.clear();
                }
                let _ = seen.send(first.trim_end().to_owned());
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntile"
                );
                stream.get_mut().write_all(answer.as_bytes()).await.unwrap();
            }
        });
        (port, lines)
    }

    fn engine_via(port: u16) -> HttpEngine {
        let mut config = ServerConfig::default();
        config.network.proxy = settings("http", "127.0.0.1", port);
        HttpEngine::new(&config).unwrap()
    }

    #[tokio::test]
    async fn requests_go_through_the_servers_proxy_or_the_jobs_own() {
        let (server_port, mut server_seen) = fake_proxy("200 OK").await;
        let (job_port, mut job_seen) = fake_proxy("200 OK").await;
        let engine = engine_via(server_port);
        let answer = engine
            .get("http://tiles.invalid/1/2/3", &BTreeMap::new())
            .await;
        assert_eq!((answer.code, answer.text()), (200, "tile".into()));
        assert_eq!(
            server_seen.recv().await.unwrap(),
            "GET http://tiles.invalid/1/2/3 HTTP/1.1"
        );

        let job_proxy = settings("http", "127.0.0.1", job_port).proxy().unwrap();
        let job = engine.tuned("", 0, job_proxy.as_ref()).unwrap();
        assert_eq!(
            job.get("http://tiles.invalid/4/5/6", &BTreeMap::new())
                .await
                .code,
            200
        );
        assert_eq!(
            job_seen.recv().await.unwrap(),
            "GET http://tiles.invalid/4/5/6 HTTP/1.1"
        );
        // A job without a proxy of its own keeps the server's.
        let same = engine.tuned("agent", 1000, None).unwrap();
        assert_eq!(
            same.get("http://tiles.invalid/7/8/9", &BTreeMap::new())
                .await
                .code,
            200
        );
        assert_eq!(
            server_seen.recv().await.unwrap(),
            "GET http://tiles.invalid/7/8/9 HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn a_proxy_change_reaches_every_clone_but_not_a_tuned_client() {
        let (first_port, mut first_seen) = fake_proxy("200 OK").await;
        let (next_port, mut next_seen) = fake_proxy("200 OK").await;
        let engine = engine_via(first_port);
        let clone = engine.clone();
        let tuned = engine.tuned("agent", 0, None).unwrap();
        let next = settings("http", "127.0.0.1", next_port).proxy().unwrap();
        engine.set_proxy(next, None).unwrap();

        assert_eq!(
            clone
                .get("http://tiles.invalid/1", &BTreeMap::new())
                .await
                .code,
            200
        );
        assert_eq!(
            next_seen.recv().await.unwrap(),
            "GET http://tiles.invalid/1 HTTP/1.1"
        );
        assert_eq!(
            tuned
                .get("http://tiles.invalid/2", &BTreeMap::new())
                .await
                .code,
            200
        );
        assert_eq!(
            first_seen.recv().await.unwrap(),
            "GET http://tiles.invalid/2 HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn a_ban_behind_tor_asks_for_a_new_exit() {
        let (proxy_port, _) = fake_proxy("403 Forbidden").await;
        let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = ServerConfig::default();
        config.network.proxy = settings("http", "127.0.0.1", proxy_port);
        config.network.proxy.tor.enable = true;
        config.network.proxy.tor.control_port = control.local_addr().unwrap().port();
        let told = tokio::spawn(async move {
            let (stream, _) = control.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut told = Vec::new();
            for _ in 0..2 {
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                told.push(line.trim_end().to_owned());
                stream.get_mut().write_all(b"250 OK\r\n").await.unwrap();
            }
            told
        });
        let engine = HttpEngine::new(&config).unwrap();
        assert_eq!(
            engine
                .get("http://tiles.invalid/1/2/3", &BTreeMap::new())
                .await
                .code,
            403
        );
        assert_eq!(told.await.unwrap(), ["AUTHENTICATE", "SIGNAL NEWNYM"]);
    }

    #[test]
    fn a_bad_server_proxy_stops_the_start_with_the_reason() {
        let mut config = ServerConfig::default();
        config.network.proxy = settings("ftp", "127.0.0.1", 21);
        let error = HttpEngine::new(&config).err().unwrap();
        assert!(
            error.starts_with("server.json, network.proxy: proxy protocol"),
            "{error}"
        );
    }
}
