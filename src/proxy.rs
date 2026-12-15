//! Proxies for tile downloads (the proxy part of src/http-engine.ts and src/tor.ts).
//!
//! The server's proxy (`network.proxy` in server.json) carries every request;
//! a download job may name its own instead. When the server's proxy is Tor,
//! a 403 answer asks Tor for a new exit (signal NEWNYM).

use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// Proxy settings as server.json and the UI's job dialog write them
/// (iNetworkConfig.proxy of the old server).
/// Off and empty by default: the address must be given.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ProxySettings {
    pub enable: bool,
    pub server: ProxyServer,
    pub auth_required: bool,
    pub auth: ProxyAuth,
    pub tor: TorSettings,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProxyServer {
    /// http, https, socks (= socks5h), socks5, socks5h, socks4, socks4a.
    pub protocol: String,
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProxyAuth {
    pub username: String,
    pub password: String,
}

/// Tor's control port on the proxy's host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct TorSettings {
    pub enable: bool,
    /// The plain password whose hash is HashedControlPassword in torrc.
    pub password: String,
    pub control_port: u16,
}

impl Default for TorSettings {
    fn default() -> Self {
        Self {
            enable: false,
            password: String::new(),
            control_port: 9051,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyError {
    Protocol,
    Host,
    Port,
    User,
}

impl fmt::Display for ProxyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ProxyError::Protocol => {
                "proxy protocol must be http, https, socks, socks5, socks5h, socks4 or socks4a"
            }
            ProxyError::Host => "proxy host is empty or not a host name",
            ProxyError::Port => "proxy port is 0",
            ProxyError::User => "proxy login is empty while authorization is on",
        })
    }
}

/// A checked proxy address, login included.
#[derive(Debug, Clone, PartialEq)]
pub struct Proxy {
    url: Url,
}

impl Proxy {
    pub fn reqwest(&self) -> reqwest::Proxy {
        reqwest::Proxy::all(self.url.clone()).expect("a checked proxy url")
    }
}

impl ProxySettings {
    /// `None` when the proxy is off.
    pub fn proxy(&self) -> Result<Option<Proxy>, ProxyError> {
        if !self.enable {
            return Ok(None);
        }
        let scheme = scheme_of(&self.server.protocol).ok_or(ProxyError::Protocol)?;
        let host = self.server.host.trim();
        if host.is_empty() || host.contains(['/', '@', '?', '#', ' ']) {
            return Err(ProxyError::Host);
        }
        if self.server.port == 0 {
            return Err(ProxyError::Port);
        }
        let host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        let mut url = Url::parse(&format!("{scheme}://{host}:{}", self.server.port))
            .map_err(|_| ProxyError::Host)?;
        if self.auth_required {
            let user = self.auth.username.trim();
            if user.is_empty() {
                return Err(ProxyError::User);
            }
            url.set_username(user).map_err(|_| ProxyError::Host)?;
            url.set_password(Some(&self.auth.password))
                .map_err(|_| ProxyError::Host)?;
        }
        Ok(Some(Proxy { url }))
    }

    /// Tor's control port, when the proxy is on and is Tor.
    pub fn tor(&self) -> Option<Tor> {
        (self.enable && self.tor.enable).then(|| {
            Tor::new(
                self.server.host.trim(),
                self.tor.control_port,
                &self.tor.password,
            )
        })
    }
}

/// `socks` resolves names on the proxy, as socks-proxy-agent did: Tor needs it.
fn scheme_of(protocol: &str) -> Option<&'static str> {
    Some(match protocol.trim().to_ascii_lowercase().as_str() {
        "http" => "http",
        "https" => "https",
        "socks" | "socks5h" => "socks5h",
        "socks5" => "socks5",
        "socks4" => "socks4",
        "socks4a" => "socks4a",
        _ => return None,
    })
}

/// Tor ignores a second NEWNYM within 10 seconds; so does this.
const NEWNYM_PAUSE: Duration = Duration::from_secs(10);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);

/// Tor's control port: asks for a new exit when a source bans the current one.
#[derive(Debug)]
pub struct Tor {
    host: String,
    port: u16,
    password: String,
    last: Mutex<Option<Instant>>,
}

impl Tor {
    pub fn new(host: &str, port: u16, password: &str) -> Self {
        Self {
            host: host.into(),
            port,
            password: password.into(),
            last: Mutex::new(None),
        }
    }

    /// Asks for a new exit, at most once in [`NEWNYM_PAUSE`]; `true` when Tor agreed.
    pub async fn new_identity(&self) -> bool {
        {
            let mut last = self.last.lock().expect("tor lock");
            if last.is_some_and(|at| at.elapsed() < NEWNYM_PAUSE) {
                return false;
            }
            *last = Some(Instant::now());
        }
        match tokio::time::timeout(CONTROL_TIMEOUT, self.signal_newnym()).await {
            Ok(Ok(())) => {
                log::info!("tor: new exit requested");
                true
            }
            Ok(Err(e)) => {
                log::warn!("tor control {}:{}: {e}", self.host, self.port);
                false
            }
            Err(_) => {
                log::warn!("tor control {}:{}: no answer", self.host, self.port);
                false
            }
        }
    }

    async fn signal_newnym(&self) -> Result<(), String> {
        let stream = TcpStream::connect((self.host.as_str(), self.port))
            .await
            .map_err(|e| e.to_string())?;
        let mut stream = BufReader::new(stream);
        command(&mut stream, &authenticate(&self.password)).await?;
        command(&mut stream, "SIGNAL NEWNYM").await
    }
}

fn authenticate(password: &str) -> String {
    if password.is_empty() {
        return "AUTHENTICATE".into();
    }
    let quoted = password.replace('\\', "\\\\").replace('"', "\\\"");
    format!("AUTHENTICATE \"{quoted}\"")
}

/// Sends one line and expects Tor's `250` answer.
async fn command(stream: &mut BufReader<TcpStream>, line: &str) -> Result<(), String> {
    stream
        .get_mut()
        .write_all(format!("{line}\r\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut answer = String::new();
    stream
        .read_line(&mut answer)
        .await
        .map_err(|e| e.to_string())?;
    if answer.starts_with("250") {
        Ok(())
    } else {
        let verb = line.split(' ').next().unwrap_or_default();
        Err(format!("{verb}: {}", answer.trim()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tokio::net::TcpListener;

    pub(crate) fn settings(protocol: &str, host: &str, port: u16) -> ProxySettings {
        ProxySettings {
            enable: true,
            server: ProxyServer {
                protocol: protocol.into(),
                host: host.into(),
                port,
            },
            ..ProxySettings::default()
        }
    }

    fn url_of(settings: &ProxySettings) -> String {
        settings.proxy().unwrap().unwrap().url.to_string()
    }

    #[test]
    fn a_proxy_is_built_from_the_settings() {
        assert_eq!(ProxySettings::default().proxy(), Ok(None));
        assert_eq!(
            url_of(&settings(" SOCKS ", "127.0.0.1", 9050)),
            "socks5h://127.0.0.1:9050"
        );
        assert_eq!(url_of(&settings("http", "::1", 8080)), "http://[::1]:8080/");
        let mut with_login = settings("socks5", "proxy.lan", 1080);
        with_login.auth_required = true;
        with_login.auth = ProxyAuth {
            username: "me".into(),
            password: "p@ss:word".into(),
        };
        assert_eq!(
            url_of(&with_login),
            "socks5://me:p%40ss%3Aword@proxy.lan:1080"
        );
    }

    #[test]
    fn bad_settings_are_named() {
        assert_eq!(settings("ftp", "h", 1).proxy(), Err(ProxyError::Protocol));
        assert_eq!(settings("", "h", 1).proxy(), Err(ProxyError::Protocol));
        assert_eq!(settings("http", " ", 1).proxy(), Err(ProxyError::Host));
        assert_eq!(settings("http", "a/b", 1).proxy(), Err(ProxyError::Host));
        assert_eq!(settings("http", "h", 0).proxy(), Err(ProxyError::Port));
        let mut no_user = settings("http", "h", 1);
        no_user.auth_required = true;
        assert_eq!(no_user.proxy(), Err(ProxyError::User));
    }

    #[test]
    fn tor_is_asked_only_when_the_proxy_is_on() {
        let mut tor = settings("socks", "127.0.0.1", 9050);
        assert!(tor.tor().is_none());
        tor.tor.enable = true;
        assert!(tor.tor().is_some());
        tor.enable = false;
        assert!(tor.tor().is_none());
    }

    /// A control port that answers `answers` in turn and hands back what it was told.
    async fn control_port(
        answers: &'static [&'static str],
    ) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let told = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut told = Vec::new();
            for answer in answers {
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                told.push(line.trim_end().to_owned());
                stream.get_mut().write_all(answer.as_bytes()).await.unwrap();
            }
            told
        });
        (port, told)
    }

    #[tokio::test]
    async fn tor_gets_a_new_exit_once_in_a_while() {
        let (port, told) = control_port(&["250 OK\r\n", "250 OK\r\n"]).await;
        let tor = Tor::new("127.0.0.1", port, r#"se"cret"#);
        assert!(tor.new_identity().await);
        assert_eq!(
            told.await.unwrap(),
            [r#"AUTHENTICATE "se\"cret""#, "SIGNAL NEWNYM"]
        );
        // Too soon: Tor is not asked again.
        assert!(!tor.new_identity().await);
    }

    #[tokio::test]
    async fn a_wrong_password_is_no_new_exit() {
        let (port, told) = control_port(&["515 Authentication failed\r\n"]).await;
        let tor = Tor::new("127.0.0.1", port, "");
        assert!(!tor.new_identity().await);
        assert_eq!(told.await.unwrap(), ["AUTHENTICATE"]);
    }
}
