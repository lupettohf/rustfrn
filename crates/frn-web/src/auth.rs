//! Password and sessions.
use crate::{WebConfig, SECTION};
use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use frn_common::ini::Ini;
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::IpAddr,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

const IDLE: Duration = Duration::from_secs(12 * 3600);
const LIFETIME: Duration = Duration::from_secs(7 * 24 * 3600);
const MAX_SESSIONS: usize = 32;
/// Wrong passwords from one address before it has to wait.
const FREE_TRIES: u32 = 5;
const MAX_WAIT: u64 = 300;
const MAX_TRACKED: usize = 4096;
pub const MIN_PASSWORD: usize = 10;
pub const MAX_PASSWORD: usize = 256;

struct Session {
    created: Instant,
    used: Instant,
}

struct Failures {
    count: u32,
    until: Instant,
}

/// Wrong passwords no longer count after this time without another one.
const FORGIVE: Duration = Duration::from_secs(900);

pub struct Auth {
    cfg: WebConfig,
    hash: Mutex<String>,
    sessions: Mutex<HashMap<String, Session>>,
    failures: Mutex<HashMap<IpAddr, Failures>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(|e| format!("random numbers: {e}"))?;
    Ok(b)
}

fn hash(password: &str) -> Result<String, String> {
    let salt = SaltString::encode_b64(&random::<16>()?).map_err(|e| e.to_string())?;
    Ok(Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| e.to_string())?.to_string())
}

fn verify(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

/// Addresses that one person can change at will count as one.
pub fn origin(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(a) => {
            let mut s = a.segments();
            s[4..].fill(0);
            IpAddr::V6(s.into())
        }
        v4 => v4,
    }
}

fn first_password(path: &Path) -> Result<String, String> {
    let open = |o: &mut std::fs::OpenOptions| o.custom_flags(libc::O_NOFOLLOW).open(path);
    match open(std::fs::OpenOptions::new().read(true)) {
        Ok(f) => {
            use std::os::unix::fs::MetadataExt;
            let m = f.metadata().map_err(|e| e.to_string())?;
            // SAFETY: geteuid has no preconditions.
            if m.mode() & 0o022 != 0 || m.uid() != 0 && m.uid() != unsafe { libc::geteuid() } {
                return Err("other users can change the file; delete it to get a new one".into());
            }
            let mut s = String::new();
            f.take(1000).read_to_string(&mut s).map_err(|e| e.to_string())?;
            let s = s.trim();
            if s.len() < MIN_PASSWORD {
                return Err("the password in the file is too short".into());
            }
            return Ok(s.into());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    // 32 symbols: every one is worth five bits, without look-alikes.
    const SYMBOLS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let password: String =
        random::<20>()?.iter().map(|b| char::from(SYMBOLS[usize::from(b % 32)])).collect();
    let mut f = open(std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600)).map_err(|e| e.to_string())?;
    writeln!(f, "{password}").map_err(|e| e.to_string())?;
    Ok(password)
}

impl Auth {
    pub fn new(cfg: WebConfig) -> Result<Self, String> {
        let h = match &cfg.password_hash {
            Some(h) => {
                PasswordHash::new(h).map_err(|e| format!("[Web].WebPasswordHash is not usable: {e}"))?;
                h.clone()
            }
            None => {
                let p = &cfg.first_password;
                hash(&first_password(p).map_err(|e| format!("password file {}: {e}", p.display()))?)?
            }
        };
        Ok(Self { cfg, hash: Mutex::new(h), sessions: Mutex::default(), failures: Mutex::default() })
    }

    pub fn has_own_password(&self) -> bool {
        !self.cfg.first_password.exists()
    }

    /// Seconds this address still has to wait before it may try again.
    pub fn wait(&self, ip: IpAddr) -> u64 {
        let now = Instant::now();
        lock(&self.failures).get(&origin(ip)).map_or(0, |f| {
            let left = f.until.saturating_duration_since(now);
            left.as_secs() + u64::from(left.subsec_nanos() > 0)
        })
    }

    /// Slow on purpose: run it where blocking is allowed.
    pub fn login(&self, ip: IpAddr, password: &str) -> Result<Option<String>, String> {
        if password.len() > MAX_PASSWORD || !verify(password, &lock(&self.hash).clone()) {
            self.failed(origin(ip));
            return Ok(None);
        }
        lock(&self.failures).remove(&origin(ip));
        self.open_session().map(Some)
    }

    fn failed(&self, ip: IpAddr) {
        let now = Instant::now();
        let mut f = lock(&self.failures);
        if f.len() >= MAX_TRACKED && !f.contains_key(&ip) {
            f.retain(|_, e| e.until + Duration::from_secs(3600) > now);
            // The least suspicious one makes room, so that nobody can end
            // their own waiting time by using many addresses.
            if f.len() >= MAX_TRACKED {
                if let Some(old) = f.iter().min_by_key(|(_, e)| (e.count, e.until)).map(|(ip, _)| *ip) {
                    f.remove(&old);
                }
            }
        }
        let e = f.entry(ip).or_insert(Failures { count: 0, until: now });
        if now.saturating_duration_since(e.until) > FORGIVE {
            e.count = 0;
        }
        e.count = e.count.saturating_add(1);
        let secs = if e.count < FREE_TRIES { 0 } else { MAX_WAIT.min(1 << (e.count - FREE_TRIES + 1).min(16)) };
        e.until = now + Duration::from_secs(secs);
    }

    fn open_session(&self) -> Result<String, String> {
        let token = crate::hex(&random::<32>()?);
        let now = Instant::now();
        let mut s = lock(&self.sessions);
        if s.len() >= MAX_SESSIONS {
            if let Some(old) = s.iter().min_by_key(|(_, v)| v.used).map(|(k, _)| k.clone()) {
                s.remove(&old);
            }
        }
        s.insert(token.clone(), Session { created: now, used: now });
        Ok(token)
    }

    pub fn valid(&self, token: &str) -> bool {
        let now = Instant::now();
        let mut s = lock(&self.sessions);
        s.retain(|_, v| now - v.used < IDLE && now - v.created < LIFETIME);
        s.get_mut(token).map(|v| v.used = now).is_some()
    }

    pub fn logout(&self, token: &str) {
        lock(&self.sessions).remove(token);
    }

    /// The password in the configuration file has changed.
    pub fn replace_hash(&self, new: &str) {
        let mut h = lock(&self.hash);
        if *h != new && PasswordHash::new(new).is_ok() {
            *h = new.into();
            lock(&self.sessions).clear();
        }
    }

    /// Stores a new password; everybody has to log in again. Returns a new
    /// session for whoever changed it.
    pub fn change(&self, ip: IpAddr, old: &str, new: &str) -> Result<String, String> {
        if !(MIN_PASSWORD..=MAX_PASSWORD).contains(&new.len()) {
            return Err(format!("The new password needs at least {MIN_PASSWORD} characters."));
        }
        if old.len() > MAX_PASSWORD || !verify(old, &lock(&self.hash).clone()) {
            self.failed(origin(ip));
            return Err("The current password is not right.".into());
        }
        let h = hash(new)?;
        let path = &self.cfg.ini;
        let _file = crate::file_lock(path);
        let save = || -> Result<(), String> {
            let mut ini = Ini::load(path).map_err(|e| e.to_string())?;
            ini.set(SECTION, "WebPasswordHash", &h)?;
            ini.save(path).map_err(|e| e.to_string())
        };
        save().map_err(|e| format!("The password could not be saved to {}: {e}", path.display()))?;
        *lock(&self.hash) = h;
        let _ = std::fs::remove_file(&self.cfg.first_password);
        lock(&self.sessions).clear();
        self.open_session()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn config(dir: &Path) -> WebConfig {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let ini = dir.join("a.ini");
        std::fs::write(&ini, "[Server]\nA=1\n").unwrap();
        WebConfig::from_ini(&Ini::load(&ini).unwrap(), ini, dir.join("pw.txt"), 1).unwrap()
    }

    #[test]
    fn password_life() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("frnweb-auth-{}", std::process::id()));
        let cfg = config(&dir);
        let a = Auth::new(cfg.clone()).unwrap();
        let ip: IpAddr = "10.0.0.1".parse().unwrap();
        assert_eq!(std::fs::metadata(&cfg.first_password).unwrap().permissions().mode() & 0o777, 0o600);
        let first = std::fs::read_to_string(&cfg.first_password).unwrap().trim().to_owned();
        assert_eq!(first.len(), 20);
        assert!(!a.has_own_password());
        let t = a.login(ip, &first).unwrap().unwrap();
        assert!(a.valid(&t) && !a.valid("x"));
        // The same password still works after a restart.
        assert!(Auth::new(cfg.clone()).unwrap().login(ip, &first).unwrap().is_some());
        assert!(a.change(ip, "wrong", "long enough 1").is_err());
        assert!(a.change(ip, &first, "short").is_err());
        let n = a.change(ip, &first, "long enough 1").unwrap();
        assert!(!a.valid(&t) && a.valid(&n) && a.has_own_password());
        let text = std::fs::read_to_string(&cfg.ini).unwrap();
        assert!(text.contains("A=1") && text.contains("WebPasswordHash=$argon2id$") && !text.contains("long enough"));
        a.logout(&n);
        assert!(!a.valid(&n));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn guessing_gets_slow() {
        let dir = std::env::temp_dir().join(format!("frnweb-guess-{}", std::process::id()));
        let a = Auth::new(config(&dir)).unwrap();
        let ip: IpAddr = "2001:db8::1".parse().unwrap();
        for _ in 0..FREE_TRIES {
            a.failed(origin(ip));
        }
        assert!(a.wait("2001:db8::ffff".parse().unwrap()) >= 1);
        assert_eq!(a.wait("2001:db8:1::1".parse().unwrap()), 0);
        for _ in 0..40 {
            a.failed(origin(ip));
        }
        assert!((MAX_WAIT - 1..=MAX_WAIT).contains(&a.wait(ip)));
        let _ = std::fs::remove_dir_all(dir);
    }
}
