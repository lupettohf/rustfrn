//! The first start: a configuration that is still incomplete, marked with
//! `[Web] WebSetup=Yes`, until the assistant on the web page has filled it in.
use crate::{auth, WebConfig, SECTION};
use frn_common::{fsutil::create_private, ini::Ini, value::parse_bool};
use std::{io::Write, path::Path};

const MARK: &str = "WebSetup";

/// While this is so, missing entries are no mistakes, and the program stays
/// away from the network.
pub fn pending(ini: &Ini) -> bool {
    ini.get(SECTION, MARK).and_then(parse_bool).unwrap_or(false)
}

/// Returns whether the mark was there.
pub fn finish(ini: &mut Ini) -> bool {
    ini.delete(SECTION, MARK)
}

/// Gives entries a value that are needed for reading the configuration.
pub fn fill(ini: &mut Ini, needed: &[(&str, &str, &str)]) -> Result<(), String> {
    for (section, key, value) in needed {
        if ini.get(section, key).is_none() {
            ini.set(section, key, value)?;
        }
    }
    Ok(())
}

/// Makes the configuration usable for a start with the assistant: a missing
/// file is written, an incomplete one gets the mark, a complete one stays as
/// it is. Returns what the user has to know.
pub fn prepare(
    path: &Path,
    starter: impl FnOnce() -> Result<String, String>,
    load: impl Fn(&Path) -> Result<WebConfig, String>,
) -> Result<String, String> {
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    if !path.exists() {
        let text = starter()?;
        create_private(path).and_then(|mut f| f.write_all(text.as_bytes())).map_err(failed)?;
    }
    let web = match load(path) {
        Ok(w) => w,
        Err(_) => {
            let old = std::fs::read(path).map_err(failed)?;
            let mut ini = Ini::load(path).map_err(failed)?;
            ini.set(SECTION, MARK, "Yes")?;
            ini.save(path).map_err(failed)?;
            // Something else is wrong than missing entries.
            load(path).and_then(with_page).inspect_err(|_| drop(frn_common::fsutil::write_atomic(path, &old)))?
        }
    };
    invitation(&with_page(web)?)
}

fn with_page(web: WebConfig) -> Result<WebConfig, String> {
    if web.enabled {
        return Ok(web);
    }
    Err("The assistant is a web page, but [Web].WebEnabled=No switches these off".into())
}

fn invitation(web: &WebConfig) -> Result<String, String> {
    let mut at = web.listen[0];
    if at.ip().is_unspecified() {
        at.set_ip(if at.is_ipv4() { [127, 0, 0, 1].into() } else { std::net::Ipv6Addr::LOCALHOST.into() });
    }
    let password = match &web.password_hash {
        Some(_) => "the one you have set".into(),
        None => auth::first_password(&web.first_password).map_err(|e| format!("{}: {e}", web.first_password.display()))?,
    };
    Ok(format!("Open this page in a browser on this computer:\n\n  http://{at}{}/#/setup\n  Password: {password}\n", web.base))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_incomplete_and_broken_files() {
        let dir = std::env::temp_dir().join(format!("frnweb-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let load = |p: &Path| {
            let mut ini = Ini::load(p).map_err(|e| e.to_string())?;
            if pending(&ini) {
                fill(&mut ini, &[("A", "Need", "-")])?;
            }
            ini.get("A", "Need").ok_or("Need is missing")?;
            if ini.get("A", "Bad").is_some() {
                return Err("bad".into());
            }
            WebConfig::from_ini(&ini, p.into(), dir.join("pw.txt"), 8022)
        };
        let text = |p: &Path| std::fs::read_to_string(p).unwrap();
        let new = dir.join("new.ini");
        let note = prepare(&new, || Ok("[A]\nX=1\n".into()), load).unwrap();
        assert!(text(&new).contains("X=1") && text(&new).contains("WebSetup=Yes"));
        assert!(note.contains("http://127.0.0.1:8022/#/setup") && note.contains(text(&dir.join("pw.txt")).trim()), "{note}");
        // Again: nothing gets lost.
        assert_eq!(prepare(&new, || panic!(), load).unwrap(), note);
        let mut ini = Ini::load(&new).unwrap();
        assert!(finish(&mut ini) && !pending(&ini) && !finish(&mut ini));

        let full = dir.join("full.ini");
        std::fs::write(&full, "[A]\nNeed=1\n").unwrap();
        prepare(&full, || panic!(), load).unwrap();
        assert_eq!(text(&full), "[A]\nNeed=1\n");

        let broken = dir.join("broken.ini");
        std::fs::write(&broken, "[A]\nBad=1\n").unwrap();
        assert_eq!(prepare(&broken, || panic!(), load).unwrap_err(), "bad");
        assert_eq!(text(&broken), "[A]\nBad=1\n");
        for off in ["[A]\nNeed=1\n[Web]\nWebEnabled=No\n", "[Web]\nWebEnabled=No\n"] {
            std::fs::write(&broken, off).unwrap();
            assert!(prepare(&broken, || panic!(), load).unwrap_err().contains("WebEnabled"));
            assert_eq!(text(&broken), off);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
