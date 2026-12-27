//! The REST API: `/api/v1/...`, with access tokens limited to scopes and,
//! where configured, scopes that are open to everybody.
use frn_common::{ini::Ini, value::parse_bool};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::IpAddr,
    path::Path,
    sync::Mutex,
    time::Instant,
};

const SECTION: &str = "Api";
const TOKEN_KEY: &str = "ApiToken.";
const TOKEN_PREFIX: &str = "frn_";
const MAX_TOKENS: usize = 50;

/// All scopes, and whether each may be given to the public.
pub const SCOPES: [(&str, bool); 6] =
    [("status", true), ("clients", true), ("chat", false), ("moderate", false), ("control", false), ("settings", false)];

/// One endpoint. Parts of the path in braces become arguments of the call,
/// together with the fields of the JSON body.
pub struct Route {
    pub method: &'static str,
    pub path: &'static str,
    pub scope: &'static str,
    /// Method of [`crate::App::call`].
    pub call: &'static str,
    /// Arguments that are always the same, as JSON.
    pub fixed: &'static str,
    pub about: &'static str,
}

/// Shorthand for the tables of endpoints, one line each.
pub const fn route(
    method: &'static str,
    path: &'static str,
    scope: &'static str,
    call: &'static str,
    fixed: &'static str,
    about: &'static str,
) -> Route {
    Route { method, path, scope, call, fixed, about }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub name: String,
    pub scopes: Vec<String>,
    /// SHA-256; tokens are random enough not to need a slow hash.
    hash: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ApiConfig {
    pub enabled: bool,
    pub public: Vec<String>,
    pub tokens: Vec<Token>,
}

fn scopes(text: &str) -> Result<Vec<String>, String> {
    let mut v: Vec<String> = Vec::new();
    for s in text.split([',', ' ']).filter(|s| !s.is_empty()) {
        let s = s.to_ascii_lowercase();
        if !SCOPES.iter().any(|(n, _)| *n == s) {
            return Err(format!("unknown scope: {s}"));
        }
        if !v.contains(&s) {
            v.push(s);
        }
    }
    Ok(v)
}

fn digest(token: &str) -> String {
    crate::hex(&Sha256::digest(token.as_bytes()))
}

fn valid_name(n: &str) -> bool {
    (1..=40).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

impl ApiConfig {
    pub fn from_ini(ini: &Ini) -> Result<Self, String> {
        let get = |k: &str| ini.get(SECTION, k);
        let enabled = match get("ApiEnabled") {
            None => false,
            Some(v) => parse_bool(v).ok_or(format!("Parameter [Api].ApiEnabled: Yes or No expected: {v}"))?,
        };
        let public = scopes(get("ApiPublicScopes").unwrap_or_default())
            .map_err(|e| format!("Parameter [Api].ApiPublicScopes: {e}"))?;
        if let Some(s) = public.iter().find(|s| !SCOPES.contains(&(s.as_str(), true))) {
            return Err(format!("Parameter [Api].ApiPublicScopes: {s} cannot be public"));
        }
        let mut tokens = Vec::new();
        for (k, v) in ini.keys(SECTION) {
            let Some(name) = k.get(..TOKEN_KEY.len()).filter(|p| p.eq_ignore_ascii_case(TOKEN_KEY)).map(|p| &k[p.len()..]) else {
                continue;
            };
            let (hash, list) = v.split_once(' ').unwrap_or((v, ""));
            if hash.len() != 64 || !valid_name(name) {
                return Err(format!("Parameter [Api].{k} is damaged"));
            }
            let scopes = scopes(list).map_err(|e| format!("Parameter [Api].{k}: {e}"))?;
            tokens.push(Token { name: name.into(), scopes, hash: hash.to_ascii_lowercase() });
        }
        Ok(Self { enabled, public, tokens })
    }

    /// Whether a request may use a scope. `Err` tells how to answer: false
    /// for a missing or wrong token, true for one without this scope.
    pub fn permits(&self, token: Option<&str>, scope: &str) -> Result<(), bool> {
        if self.public.iter().any(|s| s == scope) {
            return Ok(());
        }
        let hash = digest(token.ok_or(false)?);
        // The digests of guesses tell nothing, so comparing them may be fast.
        let t = self.tokens.iter().find(|t| t.hash == hash).ok_or(false)?;
        if t.scopes.iter().any(|s| s == scope) { Ok(()) } else { Err(true) }
    }

    pub fn describe(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "public": self.public,
            "scopes": SCOPES.iter().map(|(n, _)| n).collect::<Vec<_>>(),
            "public_scopes": SCOPES.iter().filter(|(_, p)| *p).map(|(n, _)| n).collect::<Vec<_>>(),
            "tokens": self.tokens.iter().map(|t| json!({ "name": t.name, "scopes": t.scopes })).collect::<Vec<_>>(),
        })
    }
}

/// Changes the `[Api]` section on behalf of a logged-in user: `enabled`,
/// `public`, `create` {name, scopes} or `revoke` name. Returns the new
/// configuration and, once only, a new token.
pub fn change(path: &Path, args: &Value) -> Result<(ApiConfig, Option<String>), String> {
    let _file = crate::file_lock(path);
    let mut ini = Ini::load(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut token = None;
    if let Some(on) = args["enabled"].as_bool() {
        ini.set(SECTION, "ApiEnabled", if on { "Yes" } else { "No" })?;
    }
    let list = |v: &Value| {
        v.as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(","))
    };
    if let Some(p) = list(&args["public"]) {
        ini.set(SECTION, "ApiPublicScopes", &p)?;
    }
    if let Some(name) = args["revoke"].as_str() {
        if !ini.delete(SECTION, &format!("{TOKEN_KEY}{name}")) {
            return Err("There is no such token.".into());
        }
    }
    if let Some(name) = args["create"]["name"].as_str() {
        let now = ApiConfig::from_ini(&ini)?;
        if !valid_name(name) {
            return Err("Token names consist of up to 40 letters, digits, - and _.".into());
        }
        if now.tokens.len() >= MAX_TOKENS || now.tokens.iter().any(|t| t.name.eq_ignore_ascii_case(name)) {
            return Err("There is already a token of this name, or there are too many.".into());
        }
        let s = scopes(&list(&args["create"]["scopes"]).unwrap_or_default())?;
        if s.is_empty() {
            return Err("Choose at least one scope.".into());
        }
        let mut b = [0; 32];
        getrandom::fill(&mut b).map_err(|e| e.to_string())?;
        let t = format!("{TOKEN_PREFIX}{}", crate::hex(&b));
        ini.set(SECTION, &format!("{TOKEN_KEY}{name}"), &format!("{} {}", digest(&t), s.join(",")))?;
        token = Some(t);
    }
    let cfg = ApiConfig::from_ini(&ini)?;
    ini.save(path).map_err(|e| format!("{} could not be saved: {e}", path.display()))?;
    Ok((cfg, token))
}

/// Finds the endpoint and puts path, body and fixed arguments together.
pub fn find<'r>(routes: &'r [Route], method: &str, path: &str, body: Value) -> Result<(&'r Route, Value), bool> {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let mut known = false;
    for r in routes {
        let pattern: Vec<&str> = r.path.trim_matches('/').split('/').collect();
        let name = |p: &'r str| p.strip_prefix('{').and_then(|p| p.strip_suffix('}'));
        if pattern.len() != parts.len() || !pattern.iter().zip(&parts).all(|(p, v)| name(p).is_some() || p == v) {
            continue;
        }
        known = true;
        if r.method != method {
            continue;
        }
        let mut args = body.as_object().cloned().unwrap_or_default();
        for (p, v) in pattern.iter().zip(&parts) {
            if let Some(n) = name(p) {
                args.insert(n.into(), unescape(v).ok_or(true)?.into());
            }
        }
        if let Ok(Value::Object(f)) = serde_json::from_str(r.fixed) {
            args.extend(f);
        }
        return Ok((r, args.into()));
    }
    Err(known)
}

/// Undoes percent-encoding.
fn unescape(s: &str) -> Option<String> {
    let mut o = Vec::with_capacity(s.len());
    let mut b = s.bytes();
    while let Some(c) = b.next() {
        o.push(if c == b'%' {
            let d = [b.next()?, b.next()?];
            u8::from_str_radix(std::str::from_utf8(&d).ok().filter(|d| !d.starts_with('+'))?, 16).ok()?
        } else {
            c
        });
    }
    String::from_utf8(o).ok()
}

/// The list of endpoints, for people and programs.
pub fn catalogue(routes: &[Route], cfg: &ApiConfig) -> Value {
    routes
        .iter()
        .map(|r| {
            json!({
                "method": r.method, "path": format!("/api/v1{}", r.path), "scope": r.scope,
                "public": cfg.public.iter().any(|s| s == r.scope), "about": r.about,
            })
        })
        .collect()
}

const RATE: f64 = 5.0;
const BURST: f64 = 30.0;

/// Limits the requests of each address.
#[derive(Default)]
pub struct Limiter(Mutex<HashMap<IpAddr, (f64, Instant)>>);

impl Limiter {
    pub fn allow(&self, mut ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() > 10_000 {
            m.retain(|_, (_, t)| now.duration_since(*t).as_secs_f64() < BURST / RATE);
            // Newcomers in a flood share one allowance; the others keep theirs.
            if m.len() > 10_000 && !m.contains_key(&ip) {
                ip = IpAddr::from([0, 0, 0, 0]);
            }
        }
        let (left, last) = m.entry(ip).or_insert((BURST, now));
        *left = (*left + now.duration_since(*last).as_secs_f64() * RATE).min(BURST);
        *last = now;
        let ok = *left >= 1.0;
        if ok {
            *left -= 1.0;
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_scopes() {
        let p = std::env::temp_dir().join(format!("frnweb-api-{}.ini", std::process::id()));
        std::fs::write(&p, "[Server]\nA=1\n").unwrap();
        let c = |v| change(&p, &v);
        assert!(!c(json!({})).unwrap().0.enabled);
        assert!(c(json!({ "public": ["moderate"] })).is_err());
        assert!(c(json!({ "create": { "name": "a=b", "scopes": ["status"] } })).is_err());
        assert!(c(json!({ "create": { "name": "x", "scopes": ["root"] } })).is_err());
        c(json!({ "enabled": true, "public": ["status"] })).unwrap();
        let (cfg, t) = c(json!({ "create": { "name": "bot", "scopes": ["clients", "chat"] } })).unwrap();
        let t = t.unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains(&t));
        assert!(!cfg.describe().to_string().contains(&cfg.tokens[0].hash));
        assert!(cfg.enabled);
        assert_eq!(cfg.permits(None, "status"), Ok(()));
        assert_eq!(cfg.permits(None, "clients"), Err(false));
        assert_eq!(cfg.permits(Some("frn_00"), "clients"), Err(false));
        assert_eq!(cfg.permits(Some(&t), "chat"), Ok(()));
        assert_eq!(cfg.permits(Some(&t), "moderate"), Err(true));
        assert!(c(json!({ "create": { "name": "BOT", "scopes": ["chat"] } })).is_err());
        assert_eq!(c(json!({ "revoke": "bot" })).unwrap().0.permits(Some(&t), "chat"), Err(false));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn routing() {
        let routes = [
            Route { method: "GET", path: "/rooms", scope: "status", call: "rooms", fixed: "", about: "" },
            Route { method: "PUT", path: "/rooms/{room}/mutes/{id}", scope: "moderate", call: "mute", fixed: r#"{"on":true}"#, about: "" },
        ];
        let (r, a) = find(&routes, "PUT", "/rooms/A%2Fb%20c/mutes/x", json!({ "secs": 5, "on": false, "id": "y" })).unwrap();
        // Path and fixed arguments win over the body.
        assert_eq!((r.call, a), ("mute", json!({ "secs": 5, "on": true, "id": "x", "room": "A/b c" })));
        assert!(find(&routes, "GET", "/rooms/", Value::Null).is_ok());
        assert_eq!(find(&routes, "POST", "/rooms", Value::Null).err(), Some(true));
        assert_eq!(find(&routes, "GET", "/room", Value::Null).err(), Some(false));
        assert!(find(&routes, "PUT", "/rooms/%zz/mutes/x", Value::Null).is_err());
    }

    #[test]
    fn limits() {
        let l = Limiter::default();
        let ip = "10.0.0.1".parse().unwrap();
        assert_eq!((0..100).filter(|_| l.allow(ip)).count(), BURST as usize);
        assert!(l.allow("10.0.0.2".parse().unwrap()));
    }
}
