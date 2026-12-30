//! Settings as described in a text table, for showing and for checking them.
//!
//! ```text
//! = Group title | what it is about
//! [Section]
//! Key | type | default | Label | Help
//! ```
//! `!` before a key marks settings that name programs or files: they can only
//! be changed if the configuration file allows it. `~` marks settings whose
//! change interrupts the service for a moment.
//!
//! Types: `text`, `secret`, `email`, `bool`, `port`, `ports`, `hours`,
//! `time [A..B]`, `int A..B [unit]`, `num A..B [unit]`, `device`, `wire` and
//! `choice V,ALIAS=Label / ...`.
use frn_common::{ini::Ini, value::{format_time, is_valid_email, parse_bool, parse_port, parse_time, IpVersion}};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Text,
    Secret,
    Bool,
    Port,
    Email,
    /// `10024 10026/4`
    Ports,
    /// `0800-2200`
    Hours,
    /// Seconds, or with units; outside of the range the programs use the limit.
    Time(Option<(i64, i64)>),
    Number { min: f64, max: f64, whole: bool, unit: String },
    /// Names under which each value is known, and its label.
    Choice(Vec<(Vec<String>, String)>),
    Device,
    Wire,
}

#[derive(Debug)]
pub struct Setting {
    pub section: String,
    pub key: String,
    kind: Kind,
    default: String,
    label: String,
    help: String,
    guarded: bool,
    interrupts: bool,
}

#[derive(Debug)]
pub struct Group {
    title: String,
    about: String,
    pub settings: Vec<Setting>,
}

#[derive(Debug)]
pub struct Table(pub Vec<Group>);

const MAX_VALUE: usize = 4000;

impl Table {
    /// Panics on mistakes in the table, which is part of the program.
    pub fn parse(text: &str) -> Self {
        let mut groups: Vec<Group> = Vec::new();
        let mut section = String::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if let Some(t) = line.strip_prefix('=') {
                let (title, about) = t.split_once('|').unwrap_or((t, ""));
                groups.push(Group { title: title.trim().into(), about: about.trim().into(), settings: Vec::new() });
            } else if let Some(s) = line.strip_prefix('[') {
                section = s.trim_end_matches(']').into();
            } else {
                let mut f = line.splitn(5, '|').map(str::trim);
                let mut next = || f.next().unwrap_or_default().to_owned();
                let key = next();
                let g = groups.last_mut().expect("a group comes first");
                g.settings.push(Setting {
                    section: section.clone(),
                    guarded: key.contains('!'),
                    interrupts: key.contains('~'),
                    key: key.trim_start_matches(['!', '~']).into(),
                    kind: kind(&next()).unwrap_or_else(|| panic!("bad type: {line}")),
                    default: next(),
                    label: next(),
                    help: next(),
                });
            }
        }
        Self(groups)
    }

    fn find(&self, section: &str, key: &str) -> Option<&Setting> {
        self.0.iter().flat_map(|g| &g.settings).find(|s| s.section == section && s.key == key)
    }

    /// Everything a page needs to draw the settings. `get` returns the text
    /// in the file; secrets are only reported as set or not.
    pub fn describe(&self, allow_guarded: bool, get: impl Fn(&str, &str) -> Option<String>) -> Value {
        let one = |s: &Setting| {
            let v = get(&s.section, &s.key);
            let mut o = json!({
                "section": s.section, "key": s.key, "label": s.label, "help": s.help, "default": s.default,
                "interrupts": s.interrupts, "locked": s.guarded && !allow_guarded, "set": v.is_some(),
            });
            let (name, value) = match &s.kind {
                Kind::Text | Kind::Email | Kind::Ports | Kind::Hours => ("text", v),
                Kind::Secret => ("secret", None),
                Kind::Bool => ("bool", v.map(|v| parse_bool(&v).map_or(v, |b| if b { "Yes" } else { "No" }.into()))),
                Kind::Port => ("port", v),
                Kind::Time(_) => ("time", v),
                Kind::Device => ("device", v),
                Kind::Wire => ("wire", v),
                Kind::Number { min, max, unit, .. } => {
                    (o["min"], o["max"], o["unit"]) = (json!(min), json!(max), json!(unit));
                    ("number", v)
                }
                Kind::Choice(c) => {
                    o["options"] = c.iter().map(|(n, l)| json!([n[0], l])).collect();
                    ("choice", v.map(|v| known(c, &v).unwrap_or(v)))
                }
            };
            o["type"] = name.into();
            o["value"] = value.into();
            o
        };
        self.0
            .iter()
            .map(|g| json!({ "title": g.title, "about": g.about, "settings": g.settings.iter().map(one).collect::<Vec<_>>() }))
            .collect()
    }

    /// For tests: whether the program understands every name of every choice,
    /// and those of different choices differently. `read` gives what it makes
    /// of an entry. Returns the entries where that is not so.
    pub fn misread(&self, read: impl Fn(&str, &str, &str) -> String) -> Vec<String> {
        let mut bad = Vec::new();
        for s in self.0.iter().flat_map(|g| &g.settings) {
            let Kind::Choice(c) = &s.kind else { continue };
            let mut seen: Vec<String> = Vec::new();
            for (names, _) in c {
                let first = read(&s.section, &s.key, &names[0]);
                bad.extend(names.iter().filter(|n| read(&s.section, &s.key, n) != first).map(|n| format!("{}={n}", s.key)));
                if seen.contains(&first) {
                    bad.push(format!("{}={}", s.key, names[0]));
                }
                seen.push(first);
            }
        }
        bad
    }

    /// Checks one change and returns the text for the file; `None` removes
    /// the entry, so that the default applies.
    pub fn check(
        &self,
        section: &str,
        key: &str,
        value: Option<&str>,
        allow_guarded: bool,
        devices: &[String],
    ) -> Result<Option<String>, String> {
        let s = self.find(section, key).ok_or(format!("Unknown setting: {section} / {key}"))?;
        let bad = |e: &str| Err(format!("{}: {e}", s.label));
        if s.guarded && !allow_guarded {
            return bad("can only be changed in the configuration file. (WebAllowUnsafeSettings=Yes in the section [Web] lifts this.)");
        }
        let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else { return Ok(None) };
        if v.len() > MAX_VALUE || v.chars().any(char::is_control) {
            return bad("too long, or contains control characters.");
        }
        match &s.kind {
            Kind::Text | Kind::Secret => {}
            Kind::Bool if parse_bool(v).is_none() => return bad("yes or no is expected."),
            Kind::Port if parse_port(v).is_none() => return bad("a port number from 1 to 65535 is expected."),
            Kind::Email if !is_valid_email(v) => return bad("an e-mail address is expected."),
            Kind::Ports if !v.split_whitespace().all(listen_port) => return bad("ports such as 10024 10026/4 are expected."),
            Kind::Hours if !hours(v) => return bad("times such as 0800-2200 are expected."),
            Kind::Time(range) => match (parse_time(v), range) {
                (None, _) => return bad("a time such as 30, 5m, 2h or 1d is expected."),
                (Some(t), Some((a, b))) if !(*a..=*b).contains(&t) => {
                    return bad(&format!("a time from {} to {} is expected.", format_time(*a), format_time(*b)));
                }
                _ => {}
            },
            Kind::Bool | Kind::Port | Kind::Email | Kind::Ports | Kind::Hours => {}
            Kind::Number { min, max, whole, .. } => {
                let n = v.replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite() && (!whole || n.fract() == 0.0));
                if !n.is_some_and(|n| (*min..=*max).contains(&n)) {
                    return bad(&format!("a number from {min} to {max} is expected."));
                }
                if let Some(n) = n.filter(|_| *whole) {
                    return Ok(Some(format!("{n:.0}")));
                }
            }
            Kind::Choice(c) => match known(c, v) {
                Some(n) => return Ok(Some(n)),
                None => return bad("not one of the possible values."),
            },
            Kind::Device if !allow_guarded && !devices.iter().any(|d| d == v) && !plain_device(v) => {
                return bad("choose a device from the list.");
            }
            Kind::Wire if !allow_guarded && !v.split(';').all(plain_wire) => {
                return bad("only COM, CM108, USRP, GPIO, VOX, CTRL and SINUS wires with the usual device names can be set here.");
            }
            Kind::Device | Kind::Wire => {}
        }
        Ok(Some(v.into()))
    }

    /// Applies `[{section, key, value}, ...]` to a file that is then still to
    /// be checked as a whole.
    pub fn change(&self, ini: &mut Ini, changes: &Value, allow_guarded: bool, devices: &[String]) -> Result<(), String> {
        for c in changes.as_array().ok_or("No changes")? {
            let (section, key) = (c["section"].as_str().unwrap_or(""), c["key"].as_str().unwrap_or(""));
            match self.check(section, key, c["value"].as_str(), allow_guarded, devices)? {
                Some(v) => ini.set(section, key, &v)?,
                None => {
                    ini.delete(section, key);
                }
            }
        }
        Ok(())
    }
}

fn kind(t: &str) -> Option<Kind> {
    let (name, rest) = t.split_once(' ').unwrap_or((t, ""));
    Some(match name {
        "text" => Kind::Text,
        "secret" => Kind::Secret,
        "bool" => Kind::Bool,
        "port" => Kind::Port,
        "email" => Kind::Email,
        "ports" => Kind::Ports,
        "hours" => Kind::Hours,
        "time" if rest.is_empty() => Kind::Time(None),
        "time" => {
            let (a, b) = rest.split_once("..")?;
            Kind::Time(Some((a.parse().ok()?, b.parse().ok()?)))
        }
        "device" => Kind::Device,
        "wire" => Kind::Wire,
        "int" | "num" => {
            let (range, unit) = rest.split_once(' ').unwrap_or((rest, ""));
            let (a, b) = range.split_once("..")?;
            Kind::Number { min: a.parse().ok()?, max: b.parse().ok()?, whole: name == "int", unit: unit.into() }
        }
        "choice" => Kind::Choice(
            rest.split(" / ")
                .map(|c| c.split_once('=').map(|(v, l)| (v.split(',').map(|v| v.trim().into()).collect(), l.trim().into())))
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

/// The programs also understand the beginning of a name, such as `S` or `SEQ`.
fn known(c: &[(Vec<String>, String)], v: &str) -> Option<String> {
    let begins = |n: &String| n.get(..v.len()).is_some_and(|n| n.eq_ignore_ascii_case(v));
    let exact = c.iter().find(|(names, _)| names.iter().any(|n| n.eq_ignore_ascii_case(v)));
    exact.or_else(|| c.iter().find(|(names, _)| !v.is_empty() && names.iter().any(begins))).map(|(n, _)| n[0].clone())
}

fn listen_port(v: &str) -> bool {
    let (p, ip) = v.split_once('/').map_or((v, None), |(p, ip)| (p, Some(ip)));
    parse_port(p).is_some() && ip.is_none_or(|ip| IpVersion::parse(ip).is_some())
}

/// Colons and blanks are allowed, as in the client.
fn hours(v: &str) -> bool {
    let time = |t: &str| {
        let t: String = t.chars().filter(|c| *c != ':' && *c != ' ').collect();
        t.len() == 4 && t.parse::<u32>().is_ok_and(|n| n <= 2400 && n % 100 < 60)
    };
    v.split_once('-').is_some_and(|(a, b)| time(a) && time(b))
}

/// ALSA names can carry a whole plug-in configuration: `file:` even runs
/// programs. Only sound cards and the usual servers pass.
fn plain_device(v: &str) -> bool {
    if let Some(d) = v.strip_prefix("USRP:") {
        return plain_radio(d);
    }
    let v = v.strip_prefix("ALSA:").unwrap_or(v);
    let (name, args) = v.split_once(':').unwrap_or((v, ""));
    ["default", "sysdefault", "hw", "plughw", "dsnoop", "dmix", "front", "pulse", "pipewire", "jack"].contains(&name)
        && args.chars().all(|c| c.is_ascii_alphanumeric() || "_,=-".contains(c))
}

/// The radio that is connected, or one by its address. The client sends to 12.x
/// only when that is its radio; others in the network only the file can name.
fn plain_radio(d: &str) -> bool {
    d == "auto" || d.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.octets()[0] == 12)
}

/// Devices a wire may name. The client itself opens nothing else.
#[cfg(windows)]
fn plain_port(kind: &str, dev: &str) -> bool {
    let number = |d: &str| (1..=3).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit());
    let dev = dev.trim();
    match kind {
        "CM108" => number(dev) || dev.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("VID_")),
        _ => dev.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("COM")) && number(&dev[3..]),
    }
}

/// Device files a wire may name: writing to others can destroy data.
#[cfg(not(windows))]
fn plain_port(kind: &str, dev: &str) -> bool {
    const SERIAL: [&str; 9] = ["ttyS", "ttyUSB", "ttyACM", "ttyAMA", "ttyO", "ttymxc", "ttyTHS", "serial", "rfcomm"];
    let numbered = |d: &str, p: &str| d.strip_prefix(p).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let Some(d) = dev.trim().strip_prefix("/dev/") else { return false };
    if kind == "CM108" {
        return numbered(d, "hidraw");
    }
    let link = d.strip_prefix("serial/by-id/").or(d.strip_prefix("serial/by-path/"));
    SERIAL.iter().any(|p| numbered(d, p)) || link.is_some_and(|n| !n.is_empty() && !n.contains('/'))
}

fn plain_wire(v: &str) -> bool {
    let mut f = v.trim().split(':');
    let safe = |t: &str| t.chars().all(|c| c.is_ascii_alphanumeric() || "_-.,/*#+& ".contains(c)) && !t.contains("..");
    match f.next().map(str::to_ascii_uppercase).as_deref() {
        // A backslash would hide the end of the device name from this check.
        Some(k @ ("COM" | "CM108")) => f.next().is_some_and(|d| safe(d) && plain_port(k, d)) && f.all(safe),
        Some("USRP") => f.next().is_some_and(plain_radio) && f.all(safe),
        Some("VOX" | "CTRL" | "SINUS" | "GPIO") => f.all(|t| safe(t) && !t.contains('/')),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const T: &str = "= One | about\n[S]\nA | int 1..9 s | 3 | Number | help | with bar\n~P | port | 1 | Port |\nMode | choice FRN,F,3=Full / S,0=None | S | Mode |\nPw | secret | | Password |\n[T]\n!Script | text | | Script |\nDev | device | | Device |\nPTT | wire | | PTT |";

    #[test]
    fn describes_without_secrets() {
        let t = Table::parse(T);
        let ini = Ini::parse("[S]\nPw=geheim\nMode=f\n");
        let v = t.describe(false, |s, k| ini.get(s, k).map(str::to_owned));
        assert!(!v.to_string().contains("geheim"));
        let s = &v[0]["settings"];
        assert_eq!((&s[0]["help"], &s[0]["max"], &s[0]["value"]), (&json!("help | with bar"), &json!(9.0), &Value::Null));
        assert_eq!((&s[2]["value"], &s[2]["options"][1]), (&json!("FRN"), &json!(["S", "None"])));
        assert_eq!((&s[3]["set"], &s[3]["value"]), (&json!(true), &Value::Null));
        assert_eq!((&s[1]["interrupts"], &s[4]["locked"]), (&json!(true), &json!(true)));
    }

    #[test]
    fn checks_values() {
        let t = Table::parse(T);
        let c = |s: &str, k: &str, v: &str, g| t.check(s, k, Some(v), g, &["ALSA:x y".into()]);
        assert_eq!(c("S", "A", " 5 ", false), Ok(Some("5".into())));
        assert_eq!(c("S", "A", "5.0", false), Ok(Some("5".into())));
        assert_eq!(c("S", "A", "", false), Ok(None));
        assert_eq!(c("S", "Mode", "3", false), Ok(Some("FRN".into())));
        for (s, k, v) in [
            ("S", "A", "10"),
            ("S", "A", "1.5"),
            ("S", "A", "NaN"),
            ("S", "P", "0"),
            ("S", "Mode", "x"),
            ("S", "Pw", "a\nB=1"),
            ("S", "Nope", "1"),
            ("T", "Script", "/bin/sh"),
            ("T", "Dev", "ALSA:file:'|touch /tmp/x',raw"),
            ("T", "Dev", "plug:'file:x'"),
            ("T", "PTT", "FILE:/etc/x"),
            ("T", "PTT", "COM:/dev/../etc/x:RTS"),
            ("T", "PTT", "COM:C:RTS"),
            ("T", "PTT", "VOX:5;FILE:/etc/x"),
        ] {
            assert!(c(s, k, v, false).is_err(), "{k}={v}");
        }
        assert!(c("T", "Script", "/bin/sh", true).is_ok());
        assert_eq!(c("S", "Mode", "fr", false), Ok(Some("FRN".into())));
        let t = Table::parse("= G\n[S]\nE | email | | E |\nP | ports | | P |\nH | hours | | H |\nT | time 10..1800 | 300 | T |");
        for (k, v, good) in [
            ("E", "a@b.it", true),
            ("E", "x", false),
            ("E", "a@b.it, c@d.it", false),
            ("P", "10024 10026/4", true),
            ("P", "abc", false),
            ("P", "10024/5", false),
            ("H", "0800-2200", true),
            ("H", "22:00 - 06:30", true),
            ("H", "junk", false),
            ("H", "0860-2200", false),
            ("T", "5m", true),
            ("T", "5", false),
            ("T", "1h", false),
        ] {
            assert_eq!(t.check("S", k, Some(v), false, &[]).is_ok(), good, "{k}={v}");
        }
        for v in ["ALSA:default", "plughw:CARD=Device,DEV=0", "ALSA:x y", "USRP:auto", "USRP:12.1.2.3"] {
            assert!(c("T", "Dev", v, false).is_ok(), "{v}");
        }
        const PORTS: [&str; 2] =
            if cfg!(windows) { ["COM:COM12:RTS:N", "CM108:VID_0D8C&PID_000C:GPIO3"] } else { ["COM:/dev/ttyS0:RTS:N", "CM108:/dev/hidraw0:GPIO3"] };
        for v in [PORTS[0], PORTS[1], "VOX:5:VOX:N", "USRP:auto:PTT:N"] {
            assert!(c("T", "PTT", v, false).is_ok(), "{v}");
        }
        for v in ["USRP:192.168.1.1", "USRP:server.example", "USRP:"] {
            assert!(c("T", "Dev", v, false).is_err() && c("T", "PTT", &format!("{v}:PTT:N"), false).is_err(), "{v}");
        }
    }
}
