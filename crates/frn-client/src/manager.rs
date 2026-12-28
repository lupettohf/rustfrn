//! Requests to the FRN System Manager: a new account password or a dynamic one.
use crate::{config::Config, net};
use frn_common::{proto::{push_fields, push_tlv}, value::ascii_host};
use std::io::{BufRead, BufReader, Read, Write};

pub enum Outcome {
    Password(String),
    Registered,
}

fn timestamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string()
}

/// Asks, and tells the progress to `say`. The error carries the exit code.
pub fn request(c: &Config, register: bool, say: impl Fn(String)) -> Result<Outcome, (String, i32)> {
    let (a, m, t) = (&c.auth, &c.manager, &c.server.main);
    say(format!("Getting new {} password for:", if register { "static" } else { "dynamic" }));
    for (k, v) in [
        ("CallsignOpname", &a.callsign),
        ("EMail", &a.email),
        ("BandChannel", &a.band),
        ("Description", &a.description),
        ("Country", &a.country),
        ("CityCityPart", &a.city),
    ] {
        say(format!("{k}: {v}"));
    }
    if !register {
        say(format!("Server: {}:{}", t.address, t.port));
    }
    say(format!("Manager: {}:{}", m.address, m.port));
    say(format!("{}: Connecting to FRN System Manager: {}:{} ...", timestamp(), m.address, m.port));
    let fail = |e: String| (format!("FRN System Manager error: {e}"), 11);
    let proxy = c.internet.proxy.as_ref();
    let mut s = net::open(&m.address, m.port, &c.internet, proxy)
        .map_err(|e| fail(e.trim_start_matches("Error of connecting to FRN Server: ").to_owned()))?;
    say(format!("{}: Connected to FRN System Manager: OK", timestamp()));
    say(format!("{}: {} password is requested", timestamp(), if register { "Static" } else { "Dynamic" }));

    let port = t.port.to_string();
    let mut o = if register { b"IG:".to_vec() } else { b"DP:".to_vec() };
    if register {
        push_fields(&mut o, |s| a.charset.encode(s), &[
            ("ON", &a.callsign, 37),
            ("EA", &a.email, 100),
            ("BC", &a.band, 22),
            ("DS", &a.description, 50),
            ("NN", &a.country, 64),
            ("CT", &a.city, 43),
        ]);
        o.extend(b"<U8TF>");
        push_tlv(&mut o, &[
            (b'0', &a.email, 100),
            (b'2', &a.callsign, 50),
            (b'3', &a.band, 36),
            (b'4', &a.description, 70),
            (b'5', &a.country, 64),
            (b'6', &a.city, 63),
        ]);
    } else {
        push_fields(&mut o, |s| a.charset.encode(s), &[
            ("EA", &a.email, 100),
            ("PW", &a.password, 100),
            ("Sr", &ascii_host(&t.address).unwrap_or_default(), 255),
            ("Pt", &port, 5),
        ]);
        o.extend(b"<U8TF>");
        push_tlv(&mut o, &[
            (b'0', &a.email, 100),
            (b'1', &a.password, 100),
            (b'D', &t.address, 255),
            (b'E', &port, 5),
        ]);
    }
    o.extend(b"</U8TF>\r\n");
    s.write_all(&o).map_err(|e| fail(net::error_text(&e)))?;
    let mut line = String::new();
    BufReader::new(s.take(1000)).read_line(&mut line).map_err(|e| fail(net::error_text(&e)))?;
    let line = line.trim();
    if line.is_empty() || line == "-" {
        return Err(fail("PROTOCOL: no answer".into()));
    }
    if register {
        let e = |t: String, code| Err((format!("FRN System Manager error: {t}"), code));
        return match line {
            "OK" => Ok(Outcome::Registered),
            "NU" => e(format!("Callsign/User \"{}\" already in use by someone else", a.callsign), 13),
            "NOK" => e("Wrong auth value(s) or user is online".into(), 14),
            _ => e("PROTOCOL: got unknown answer".into(), 12),
        };
    }
    if line.starts_with('-') || line == "A" {
        return Err(("FRN System Manager error: invalid static password".into(), 15));
    }
    if line.len() <= 100 && line.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Ok(Outcome::Password(line.to_owned()));
    }
    Err(("FRN System Manager error: PROTOCOL: got unknown answer".into(), 12))
}
