//! Le dialogue avec le serveur Bostream. Une seule chose est gardée : le cookie de session « vs ».

use std::fmt;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::Value;

pub const AGENT: &str = "BostreamRust/2.0 (Android)";

#[derive(Debug, Clone)]
pub enum Error {
    /// La session n'est plus valable : retour à la connexion.
    Auth,
    Server(u16, String),
    Offline(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Auth => f.write_str("Connexion requise"),
            Error::Server(_, m) => f.write_str(m),
            Error::Offline(_) => f.write_str("Serveur injoignable. Vérifie ta connexion."),
        }
    }
}

pub type Res<T> = Result<T, Error>;

struct State {
    base: String,
    cookie: String,
    dir: PathBuf,
}

pub struct Net {
    state: Mutex<State>,
    agent: ureq::Agent,
    stream: ureq::Agent,
}

static NET: OnceLock<Net> = OnceLock::new();

pub fn init(dir: PathBuf, home: &str) {
    let saved = std::fs::read_to_string(dir.join("server")).unwrap_or_default();
    let cookie = std::fs::read_to_string(dir.join("session")).unwrap_or_default();
    let base = clean_base(if saved.trim().is_empty() { home } else { saved.trim() });
    let config = |total: Option<u64>| -> ureq::Agent {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(total.map(Duration::from_secs))
            .user_agent(AGENT)
            .build()
            .into()
    };
    let _ = NET.set(Net {
        state: Mutex::new(State { base, cookie: cookie.trim().to_string(), dir }),
        agent: config(Some(60)),
        stream: config(None),
    });
}

pub fn get() -> &'static Net {
    NET.get().expect("réseau non initialisé")
}

/// Une adresse de réseau local : une IP privée, ou un nom de machine sans domaine (ou en .local, .lan, .home).
fn at_home(address: &str) -> bool {
    let host = address.split(['/', ':']).next().unwrap_or_default();
    match host.parse::<std::net::Ipv4Addr>() {
        Ok(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        Err(_) => !host.contains('.') || [".local", ".lan", ".home"].iter().any(|end| host.ends_with(end)),
    }
}

pub fn clean_base(input: &str) -> String {
    let mut s = input.trim().trim_end_matches('/').to_string();
    if s.is_empty() {
        return s;
    }
    if !s.contains("://") {
        // À la maison on tape l'adresse nue ; ailleurs, toujours en HTTPS.
        let scheme = if at_home(&s) { "http" } else { "https" };
        s = format!("{scheme}://{s}");
    }
    s
}

impl Net {
    pub fn base(&self) -> String {
        self.state.lock().unwrap().base.clone()
    }

    pub fn set_base(&self, base: &str) {
        let mut st = self.state.lock().unwrap();
        let next = clean_base(base);
        if next != st.base {
            // Une session ne vaut que pour son serveur.
            st.cookie.clear();
            let _ = std::fs::remove_file(st.dir.join("session"));
        }
        st.base = next;
        let _ = std::fs::write(st.dir.join("server"), &st.base);
    }

    pub fn cookie(&self) -> String {
        self.state.lock().unwrap().cookie.clone()
    }

    pub fn forget(&self) {
        let mut st = self.state.lock().unwrap();
        st.cookie.clear();
        let _ = std::fs::remove_file(st.dir.join("session"));
    }

    /// « /api/… » ou adresse complète.
    pub fn url(&self, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else {
            format!("{}{}", self.base(), path)
        }
    }

    fn mine(&self, url: &str) -> bool {
        let base = self.base();
        url == base || url.starts_with(&format!("{base}/"))
    }

    fn keep<'a>(&self, headers: impl Iterator<Item = &'a str>) {
        for h in headers {
            let Some(value) = h.strip_prefix("vs=") else { continue };
            let value = value.split(';').next().unwrap_or("").trim().to_string();
            let mut st = self.state.lock().unwrap();
            let gone = value.is_empty() || h.contains("Max-Age=0");
            st.cookie = if gone { String::new() } else { value };
            let file = st.dir.join("session");
            if gone {
                let _ = std::fs::remove_file(file);
            } else {
                let _ = std::fs::write(file, &st.cookie);
            }
        }
    }

    /// Une requête ; renvoie le statut et le corps brut.
    pub fn raw(&self, method: &str, path: &str, body: Option<&str>) -> Res<(u16, Vec<u8>)> {
        let url = self.url(path);
        let mine = self.mine(&url);
        let cookie = if mine { self.cookie() } else { String::new() };
        let offline = |e: ureq::Error| Error::Offline(e.to_string());
        let res = match body {
            Some(body) => {
                // Le serveur exige du JSON pour toute écriture, suppression comprise.
                let mut req = match method {
                    "PUT" => self.agent.put(&url),
                    "DELETE" => self.agent.delete(&url).force_send_body(),
                    _ => self.agent.post(&url),
                }
                .header("Content-Type", "application/json");
                if !cookie.is_empty() {
                    req = req.header("Cookie", &format!("vs={cookie}"));
                }
                req.send(body).map_err(offline)?
            }
            None => {
                let mut req = if method == "HEAD" { self.agent.head(&url) } else { self.agent.get(&url) };
                if !cookie.is_empty() {
                    req = req.header("Cookie", &format!("vs={cookie}"));
                }
                req.call().map_err(offline)?
            }
        };
        let status = res.status().as_u16();
        if mine {
            let set: Vec<String> = res.headers().get_all("set-cookie").iter().filter_map(|v| v.to_str().ok().map(str::to_string)).collect();
            self.keep(set.iter().map(String::as_str));
        }
        let bytes = res.into_body().with_config().limit(96 * 1024 * 1024).read_to_vec().map_err(offline)?;
        Ok((status, bytes))
    }

    /// Un morceau d'un fichier (octets `from` à `to`), avec la taille totale quand le serveur la donne.
    /// Vu de l'extérieur, la vidéo est renvoyée vers un autre nom avec un ticket : on suit à la main, la
    /// demande de morceau reste, et la session ne part jamais ailleurs que chez nous.
    pub fn range(&self, path: &str, from: u64, to: u64) -> Res<(u16, Option<u64>, Vec<u8>)> {
        let mut url = self.url(path);
        let offline = |e: ureq::Error| Error::Offline(e.to_string());
        for _ in 0..4 {
            let cookie = if self.mine(&url) { self.cookie() } else { String::new() };
            // Trois minutes par morceau : une connexion lente doit pouvoir finir ses 4 Mo.
            let mut req = self.agent.get(&url).config().timeout_global(Some(Duration::from_secs(180))).build().header("Range", &format!("bytes={from}-{to}")).header("Accept-Encoding", "identity");
            if !cookie.is_empty() {
                req = req.header("Cookie", &format!("vs={cookie}"));
            }
            let res = req.call().map_err(offline)?;
            let status = res.status().as_u16();
            if (300..400).contains(&status)
                && let Some(next) = res.headers().get("location").and_then(|v| v.to_str().ok())
            {
                url = if next.starts_with("http") { next.to_string() } else { self.url(next) };
                continue;
            }
            if status == 401 {
                return Err(Error::Auth);
            }
            let total = res.headers().get("content-range").and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit('/').next()).and_then(|v| v.parse().ok());
            let bytes = res.into_body().with_config().limit(96 * 1024 * 1024).read_to_vec().map_err(offline)?;
            return Ok((status, total, bytes));
        }
        Err(Error::Offline("trop de redirections".into()))
    }

    /// Ce qui prend du temps (sous-titres sortis du fichier, mise à jour) : dix minutes au plus au lieu d'une.
    pub fn slow(&self, path: &str) -> Res<Vec<u8>> {
        let url = self.url(path);
        let offline = |e: ureq::Error| Error::Offline(e.to_string());
        let res = self.stream.get(&url).config().timeout_global(Some(Duration::from_secs(600))).build().header("Cookie", &format!("vs={}", self.cookie())).call().map_err(offline)?;
        let status = res.status().as_u16();
        if status != 200 {
            return Err(Error::Server(status, String::new()));
        }
        res.into_body().with_config().limit(96 * 1024 * 1024).read_to_vec().map_err(offline)
    }

    fn json(&self, status: u16, bytes: Vec<u8>) -> Res<Value> {
        let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            return Ok(value);
        }
        if status == 401 {
            return Err(Error::Auth);
        }
        let message = value["error"].as_str().map(str::to_string).unwrap_or_else(|| format!("Erreur {status} du serveur"));
        Err(Error::Server(status, message))
    }

    pub fn get_json(&self, path: &str) -> Res<Value> {
        let (status, bytes) = self.raw("GET", path, None)?;
        self.json(status, bytes)
    }

    pub fn post(&self, path: &str, body: Value) -> Res<Value> {
        let text = body.to_string();
        let (status, bytes) = self.raw("POST", path, Some(&text))?;
        self.json(status, bytes)
    }

    pub fn put(&self, path: &str, body: Value) -> Res<Value> {
        let text = body.to_string();
        let (status, bytes) = self.raw("PUT", path, Some(&text))?;
        self.json(status, bytes)
    }

    pub fn delete(&self, path: &str) -> Res<Value> {
        let (status, bytes) = self.raw("DELETE", path, Some("{}"))?;
        self.json(status, bytes)
    }

    /// Flux d'événements (Watch Party) : une ligne « data: » = un message. S'arrête quand `stop` passe à vrai.
    pub fn events(&self, path: &str, stop: Arc<AtomicBool>, mut on: impl FnMut(&str, Value)) -> Res<()> {
        let url = self.url(path);
        let cookie = self.cookie();
        let mut req = self.stream.get(&url).header("Accept", "text/event-stream");
        if !cookie.is_empty() {
            req = req.header("Cookie", &format!("vs={cookie}"));
        }
        let res = req.call().map_err(|e| Error::Offline(e.to_string()))?;
        let status = res.status().as_u16();
        if status != 200 {
            let bytes = res.into_body().with_config().limit(1 << 16).read_to_vec().unwrap_or_default();
            return self.json(status, bytes).map(|_| ());
        }
        let reader = BufReader::new(res.into_body().into_reader());
        let mut event = String::new();
        let mut data = String::new();
        for line in reader.lines() {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let line = line.map_err(|e| Error::Offline(e.to_string()))?;
            if line.is_empty() {
                if !data.is_empty() {
                    if let Ok(v) = serde_json::from_str::<Value>(&data) {
                        on(&event, v);
                    }
                }
                event.clear();
                data.clear();
            } else if let Some(rest) = line.strip_prefix("event:") {
                event = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("data:") {
                data.push_str(rest.trim_start());
            }
        }
        Ok(())
    }
}

/// Encode une valeur à mettre dans une adresse.
pub fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adresses() {
        assert_eq!(clean_base(" stream.exemple.fr/ "), "https://stream.exemple.fr");
        assert_eq!(clean_base("192.168.1.2:4173"), "http://192.168.1.2:4173");
        assert_eq!(clean_base("http://10.0.2.2:4186/"), "http://10.0.2.2:4186");
        assert_eq!(enc("L'été 1 & 2"), "L%27%C3%A9t%C3%A9%201%20%26%202");
    }
}
