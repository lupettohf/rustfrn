//! Command line: offline commands and requests to the running daemon.
use crate::{config::{local_ip, Config, ManagerMode, MANAGER_SECTIONS}, intflags, networks};
use frn_common::{chan::{self, Args, ChanError}, charset::Charset, ini::Ini, process, value::*};
use std::{io::Write, path::{Path, PathBuf}};

pub const REVISION: &str = "7348(2022-10-13)";
pub const FULL_NAME: &str = if cfg!(windows) {
    "AlterFRN-Server-r7348(2022-10-13)-Windows-amd64"
} else {
    "AlterFRN-Server-r7348(2022-10-13)-Linux-amd64"
};
const HELP: &str = include_str!("help.txt");

pub fn banner() -> String {
    let system = if cfg!(windows) { "Windows" } else { "Linux" };
    format!("FRNServer-console ({system}-amd64) revision {REVISION} [frn-server {}]", env!("CARGO_PKG_VERSION"))
}

#[derive(Debug, Default, Clone)]
struct Opts {
    config: Option<String>,
    network: Option<String>,
    time: Option<String>,
    deli: Option<char>,
    flat: bool,
    empty: bool,
    email: bool,
    ip: bool,
    id: bool,
    managers: bool,
    proto: bool,
    utf8: bool,
    help: bool,
    no_pid: bool,
}

/// How a server should be started, for the caller to act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Debug,
    Run,
    Daemon,
}

pub struct StartRequest {
    pub mode: Start,
    pub config: PathBuf,
    pub pid_file: bool,
}

pub enum Outcome {
    Exit(i32),
    Start(StartRequest),
}

#[derive(Debug)]
struct Usage(String);
type Res<T> = Result<T, Usage>;

fn usage<T>(m: impl Into<String>) -> Res<T> {
    Err(Usage(m.into()))
}

fn parse_opts(args: &[String]) -> Res<(Opts, Vec<String>)> {
    let (mut o, mut pos) = (Opts::default(), Vec::new());
    let mut it = args.iter();
    let mut only_pos = false;
    while let Some(a) = it.next() {
        if only_pos || !a.starts_with('-') || a == "-" {
            pos.push(a.clone());
            continue;
        }
        if a == "--" {
            only_pos = true;
            continue;
        }
        // (letter, inline value)
        let mut todo: Vec<(char, Option<String>)> = Vec::new();
        if let Some(l) = a.strip_prefix("--") {
            let (name, val) = l.split_once('=').map_or((l, None), |(n, v)| (n, Some(v.to_owned())));
            let c = match name {
                "cfg" | "config" => 'c',
                "net" | "network" => 'n',
                "time" => 't',
                "deli" | "delimiter" => 'r',
                "flat" => 'l',
                "empty" => 'y',
                "email" => 'e',
                "ip" => 'i',
                "id" | "serverid" => 'd',
                "manid" | "managerid" => 'm',
                "proto" => 'p',
                "full" => 'f',
                "utf8" | "utf" => 'u',
                "help" => 'h',
                "heap" => '8',
                "nopidfile" => '1',
                "dont-verify-db" => '2',
                _ => return usage(""),
            };
            todo.push((c, val));
        } else {
            for (i, c) in a[1..].char_indices() {
                if "cntr8".contains(c) {
                    let rest = &a[1 + i + c.len_utf8()..];
                    todo.push((c, (!rest.is_empty()).then(|| rest.to_owned())));
                    break;
                }
                todo.push((c, None));
            }
        }
        for (c, v) in todo {
            let mut val = || v.clone().or_else(|| it.next().cloned()).ok_or(Usage(String::new()));
            match c {
                'c' => o.config = Some(val()?),
                'n' => o.network = Some(val()?),
                't' => o.time = Some(val()?),
                'r' => o.deli = Some(parse_char(&val()?).ok_or(Usage(String::new()))?),
                '8' => drop(val()?),
                'l' => o.flat = true,
                'y' => o.empty = true,
                'e' => o.email = true,
                'i' => o.ip = true,
                'd' => o.id = true,
                'm' => o.managers = true,
                'p' => o.proto = true,
                'f' => (o.email, o.ip, o.id, o.managers, o.proto) = (true, true, true, true, true),
                'u' => o.utf8 = true,
                'h' => o.help = true,
                '1' => o.no_pid = true,
                '2' => {}
                _ => return usage(""),
            }
        }
    }
    Ok((o, pos))
}

/// Canonical command, its parameters (`?` = supplied by a flag instead) and aliases.
#[rustfmt::skip]
const COMMANDS: &[(&str, &str, &[&str])] = &[
    ("setup", "", &[]), ("debug", "", &[]), ("run", "", &["nostdout"]), ("daemon", "", &["deamon", "demon"]),
    ("help", "", &[]), ("version", "", &["revision", "ver", "rev"]),
    ("logfilename", "", &[]), ("pidfilename", "", &[]), ("mutesfilename", "", &[]),
    ("blocksfilename", "", &[]), ("adminsfilename", "", &[]), ("rightsfilename", "", &[]),
    ("modesfilename", "", &[]), ("noticesfilename", "", &[]),
    ("servercharset", "", &["servercharsetname"]),
    ("pid", "", &[]), ("stop", "", &[]), ("reopenlog", "", &["reopenlogfile"]), ("deletepidfile", "", &[]),
    ("clientid", "e", &["serverid"]),
    ("getparameter", "sk", &["getparam", "parameterget", "paramget"]),
    ("setparameter", "skv", &["parameterset", "paramset"]),
    ("clearparameter", "sk", &["parameterclear", "parameterclr", "paramclear", "paramclr", "clrparameter", "clearparam", "clrparam"]),
    ("deleteparameter", "sk", &["delparameter", "delparam", "deleteparam", "parameterdel", "paramdel", "parameterdelete", "paramdelete"]),
    ("setmanpassidx", "Mp", &[]), ("setmanemailidx", "Me", &[]), ("setmanpassaddr", "ap", &[]),
    ("setmanpassaddremail", "aep", &[]),
    ("dpid", "", &[]), ("uptime", "", &[]), ("dstop", "", &[]), ("dreopenlog", "", &["dreopenlogfile"]),
    ("list", "", &["listall", "alllist"]), ("listnet", "n", &["netlist"]), ("managers", "", &[]),
    ("threads", "", &[]), ("memoryreport", "", &["memreport", "memrep"]), ("flushdata", "", &[]),
    ("logtext", "v", &[]), ("setloglevel", "L", &["loglevelset"]),
    ("setloglevelnet", "Ln", &["setnetloglevel", "netloglevelset"]),
    ("dservmanmode", "m", &[]), ("dnetmanmode", "mn", &[]),
    ("dsetmanpassidx", "Mp", &[]), ("dsetmanemailidx", "Me", &[]), ("dsetmanpassaddr", "ap", &[]),
    ("dsetmanpassaddremail", "aep", &[]), ("dsetloglevelmanidx", "MN", &["dsetmanloglevelidx"]),
    ("managerauthenable", "M", &[]), ("managerauthdisable", "M", &[]),
    ("disconnectmanidx", "M", &[]), ("disconnectmanaddr", "a", &[]),
    ("drereadadmins", "", &[]), ("drereadmutes", "", &[]), ("drereadblocks", "", &[]),
    ("drereadrights", "", &[]), ("drereadmodes", "", &[]), ("drereadnotices", "", &[]),
    ("drereadintflags", "", &[]), ("drereadall", "", &[]),
    ("frereadadmins", "f", &[]), ("frereadmutes", "f", &[]), ("frereadblocks", "f", &[]),
    ("frereadrights", "f", &[]), ("frereadmodes", "f", &[]), ("frereadnotices", "f", &[]),
    ("frereadintflags", "f", &[]),
    ("mute", "in", &[]), ("unmute", "in", &[]), ("block", "in", &[]), ("unblock", "in", &[]),
    ("mutetemp", "tin", &["tempmute"]), ("blocktemp", "tin", &["tempblock"]),
    ("adminadd", "in", &["addadmin"]), ("admindel", "in", &["admindelete", "deladmin", "deleteadmin"]),
    ("rightadd", "en", &["addright"]), ("rightdel", "en", &["rightdelete", "delright", "deleteright"]),
    ("rightmark", "en", &["markright"]), ("rightunmark", "en", &["unmarkright"]),
    ("noticeset", "vn", &["setnotice"]), ("noticeclear", "n", &["clearnotice", "noticeclr", "clrnotice"]),
    ("connenable", "n", &["connectenable", "enableconn", "enableconnect"]),
    ("conndisable", "n", &["connectdisable", "disableconn", "disableconnect"]),
    ("connstatus", "n", &["connectstatus", "statusconn", "statusconnect"]),
    ("talkenable", "n", &["enabletalk"]), ("talkdisable", "n", &["disabletalk"]),
    ("talkstatus", "n", &["statustalk"]),
    ("move", "ino", &["clientmove", "moveclient"]),
    ("movetemp", "tino", &["tempmove", "moveclienttemp", "clientmovetemp", "tempmoveclient", "tempclientmove"]),
    ("disconnectclient", "in", &["disconnectcli", "clidisconnect", "clientdisconnect"]),
    ("disconnectnet", "n", &["netdisconnect", "disconnectnetwork", "networkdisconnect"]),
    ("disconnectall", "", &["alldisconnect"]),
    ("setintflags", "inF", &["intflagsset"]), ("clearintflags", "inF", &["intflagsclear"]),
    ("getintflags", "in", &["intflagsget"]), ("listintflags", "", &["intflagslist"]),
    ("sendhugesound", "in", &[]), ("reload", "", &["reloadconfig"]),
];

pub fn log_level(s: &str) -> Option<u8> {
    const NAMES: [&str; 8] = ["NONE", "DANGER", "WARNING", "ERRORS", "LOGIN", "ALL", "VERBOSE", "EXTRA"];
    if let Ok(n) = s.parse::<u8>() {
        return Some(n.min(7));
    }
    let up = s.to_ascii_uppercase();
    let mut hits = NAMES.iter().enumerate().filter(|(_, n)| !up.is_empty() && n.starts_with(&up));
    let hit = hits.next()?.0;
    hits.next().is_none().then_some(hit as u8)
}

struct Call<'a> {
    kinds: &'a str,
    args: Vec<String>,
}
impl Call<'_> {
    fn get(&self, kind: char) -> &str {
        self.kinds.find(kind).map_or("", |i| &self.args[i])
    }
}

fn check(kind: char, v: &str) -> Res<()> {
    let ok = |c: bool, m: String| if c { Ok(()) } else { usage(m) };
    match kind {
        'M' => ok(matches!(v, "0" | "1" | "2" | "3"), "Invalid manager index".into()),
        'L' => ok(log_level(v).is_some() && v.parse::<u8>().is_ok_and(|n| n < 8) | v.parse::<u8>().is_err(), format!("Invalid log level: {v}")),
        'N' => ok(v.parse::<u8>().is_ok_and(|n| n < 100), format!("Invalid log level: {v}")),
        'm' => ok(ManagerMode::parse(v).is_some(), "Invalid manager mode".into()),
        't' => ok(parse_time(v).is_some(), "Invalid time interval".into()),
        'i' => ok(!v.is_empty(), format!("Wrong clientid or email: {v}")),
        'e' => ok(v.contains('@'), format!("Invalid email: {v}")),
        'n' | 'o' => ok(!v.is_empty(), "Empty network name".into()),
        'F' => ok(intflags::parse_flags(v).is_some(), String::new()),
        _ => Ok(()),
    }
}

fn print_usage(exe: &str, detail: &str) {
    println!("{}", banner());
    let sep = if detail.is_empty() { "" } else { ": " };
    println!("ERROR: wrong command or flags or parameters{sep}{detail}");
    println!("Command line format:\n  {exe} [flags ...] [command [parameters ...]]");
    println!("Use \"help\" command for full help");
}

fn print_version() {
    println!("{}", banner());
    println!("Rust reimplementation of the AlterFRN server (original: alterfrn.ucoz.ru)");
}

pub fn run(argv: &[String]) -> Outcome {
    let exe = Path::new(argv.first().map_or("frn-server", |s| s))
        .file_name()
        .map_or("frn-server".into(), |n| n.to_string_lossy().into_owned());
    match dispatch(&exe, argv.get(1..).unwrap_or(&[])) {
        Ok(o) => o,
        Err(Usage(d)) => {
            print_usage(&exe, &d);
            Outcome::Exit(1)
        }
    }
}

fn dispatch(exe: &str, args: &[String]) -> Res<Outcome> {
    let (o, pos) = parse_opts(args)?;
    let name = match pos.first() {
        Some(n) => n.to_ascii_lowercase(),
        None if o.help => "help".into(),
        None => return usage(""),
    };
    let (cmd, kinds, _) = COMMANDS
        .iter()
        .find(|(c, _, al)| *c == name || al.contains(&name.as_str()))
        .ok_or(Usage(String::new()))?;
    if o.help || *cmd == "help" {
        print_version();
        println!("{FULL_NAME}\nCommand line format:\n  {exe} [flags ...] [command [parameters ...]]");
        print!("{HELP}");
        return Ok(Outcome::Exit(0));
    }
    if *cmd == "version" {
        print_version();
        return Ok(Outcome::Exit(0));
    }
    // Positional parameters; the room and the time may come from flags.
    let mut rest = pos[1..].iter();
    let flagged = |k: char| match k {
        'n' => o.network.clone(),
        't' => o.time.clone(),
        _ => None,
    };
    let need = kinds.chars().filter(|k| flagged(*k).is_none()).count();
    let all = kinds.len();
    if rest.len() < need || rest.len() > all + 1 {
        return usage("");
    }
    if rest.len() > need + 1 {
        return usage(if o.network.is_some() {
            "Ambiguous network(room) name"
        } else {
            "Ambiguous time setting"
        });
    }
    let mut call = Call { kinds, args: Vec::new() };
    for k in kinds.chars() {
        let v = flagged(k).or_else(|| rest.next().cloned()).unwrap_or_default();
        check(k, &v)?;
        call.args.push(v);
    }
    if matches!(*cmd, "mutetemp" | "blocktemp") && parse_time(call.get('t')) == Some(0) {
        return usage("Invalid time interval");
    }
    let conf = match (rest.next(), &o.config) {
        (Some(_), Some(_)) => return usage("Ambiguous config file name"),
        (Some(c), None) | (None, Some(c)) => c.clone(),
        _ => "server.ini".into(),
    };
    let conf = crate::config::base_dir(Path::new(&conf)).join(conf);

    if *cmd == "clientid" {
        println!("{}", frn_common::id::make_id(call.get('e').as_bytes()));
        return Ok(Outcome::Exit(0));
    }
    if let Some(rc) = edit_ini(cmd, &call, &conf) {
        return Ok(Outcome::Exit(rc));
    }
    if *cmd == "setup" {
        return Ok(match setup(&conf) {
            Ok(()) => Outcome::Start(StartRequest { mode: Start::Debug, config: conf, pid_file: !o.no_pid }),
            Err(e) => {
                println!("ERROR: {e}");
                Outcome::Exit(2)
            }
        });
    }
    if !conf.is_file() {
        println!("ERROR: Configuration file not found: \"{}\"", conf.display());
        println!("The command \"setup\" makes a new one");
        return Ok(Outcome::Exit(2));
    }
    let start = match *cmd {
        "debug" => Some(Start::Debug),
        "run" => Some(Start::Run),
        "daemon" => Some(Start::Daemon),
        _ => None,
    };
    if let Some(mode) = start {
        return Ok(Outcome::Start(StartRequest { mode, config: conf, pid_file: !o.no_pid }));
    }
    let cfg = match Config::load(&conf) {
        Ok(c) => c,
        Err(e) => {
            println!("ERROR: {e}");
            return Ok(Outcome::Exit(3));
        }
    };
    if let Some(rc) = offline(cmd, &cfg) {
        return Ok(Outcome::Exit(rc));
    }
    if !cfg.command_enabled {
        println!("ERROR: Command channel is not enabled with configuration file \"{}\"", conf.display());
        return Ok(Outcome::Exit(2));
    }
    Ok(Outcome::Exit(online(cmd, &call, &o, &cfg)))
}

fn edit_ini(cmd: &str, c: &Call, path: &Path) -> Option<i32> {
    if !matches!(
        cmd,
        "getparameter" | "setparameter" | "clearparameter" | "deleteparameter" | "setmanpassidx"
            | "setmanemailidx" | "setmanpassaddr" | "setmanpassaddremail"
    ) {
        return None;
    }
    let fail = |e: String| {
        println!("ERROR: {e}");
        Some(if e.starts_with("FRN System Manager not") { 30 } else if e.starts_with("Found too many") { 31 } else { 2 })
    };
    let _file = frn_common::fsutil::lock_folder(path, std::time::Duration::from_secs(1));
    let mut ini = match Ini::load(path) {
        Ok(i) => i,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && cmd == "setparameter" => Ini::default(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return fail(format!("Configuration file not found: \"{}\"", path.display()));
        }
        Err(e) => return fail(e.to_string()),
    };
    let (s, k) = (c.get('s'), c.get('k'));
    let set = |ini: &mut Ini, s: &str, k: &str, v: &str| ini.set(s, k, v).map_err(str::to_owned);
    let by_address = |ini: &Ini, mail: Option<&str>| -> Result<&'static str, String> {
        let hits: Vec<_> = MANAGER_SECTIONS
            .into_iter()
            .filter(|s| ini.get(s, "ManagerEnabled").and_then(parse_bool) == Some(true))
            .filter(|s| {
                let a = ini.get(s, "ManagerAddress").unwrap_or("sysman.lpd-net.ru");
                let m = ini.get(s, "ManagerAuthEMail").or_else(|| ini.get("Server", "ServerOwnerEMail"));
                a.eq_ignore_ascii_case(c.get('a')) && (mail.is_none() || m == mail)
            })
            .collect();
        match hits[..] {
            [one] => Ok(one),
            [] => Err(format!("FRN System Manager not found: {}", c.get('a'))),
            _ => Err(format!("Found too many FRN System Managers: {}", c.get('a'))),
        }
    };
    let section = |i: &str| MANAGER_SECTIONS[i.parse::<usize>().unwrap_or(0).min(3)];
    let r = match cmd {
        "getparameter" => {
            if let Some(v) = ini.get(s, k) {
                println!("{v}");
            }
            return Some(0);
        }
        "setparameter" => set(&mut ini, s, k, c.get('v')),
        "clearparameter" => set(&mut ini, s, k, ""),
        "deleteparameter" => {
            ini.delete(s, k);
            Ok(())
        }
        "setmanpassidx" => set(&mut ini, section(c.get('M')), "ManagerAuthPassword", c.get('p')),
        "setmanemailidx" => set(&mut ini, section(c.get('M')), "ManagerAuthEMail", c.get('e')),
        "setmanpassaddr" => {
            by_address(&ini, None).and_then(|s| set(&mut ini, s, "ManagerAuthPassword", c.get('p')))
        }
        _ => by_address(&ini, Some(c.get('e')))
            .and_then(|s| set(&mut ini, s, "ManagerAuthPassword", c.get('p'))),
    };
    match r.and_then(|()| ini.save(path).map_err(|e| e.to_string())) {
        Ok(()) => Some(0),
        Err(e) => fail(e),
    }
}

fn offline(cmd: &str, cfg: &Config) -> Option<i32> {
    let file = match cmd {
        "logfilename" => Some(&cfg.log_file),
        "pidfilename" => Some(&cfg.pid_file),
        "mutesfilename" => Some(&cfg.mutes_file),
        "blocksfilename" => Some(&cfg.blocks_file),
        // The original prints the mutes file here by mistake.
        "adminsfilename" => Some(&cfg.admins_file),
        "rightsfilename" => Some(&cfg.rights_file),
        "modesfilename" => Some(&cfg.modes_file),
        "noticesfilename" => Some(&cfg.notices_file),
        _ => None,
    };
    if let Some(f) = file {
        println!("{}", f.display());
        return Some(0);
    }
    match cmd {
        "servercharset" => println!("{}", cfg.charset_name()),
        "deletepidfile" => drop(std::fs::remove_file(&cfg.pid_file)),
        "pid" => match process::read_pid(&cfg.pid_file) {
            Ok(p) => println!("{p}"),
            Err(e) => {
                println!("ERROR: {e}");
                return Some(5);
            }
        },
        "reload" if cfg.command_enabled => return None,
        "stop" | "reopenlog" | "reload" => match process::read_pid(&cfg.pid_file) {
            Err(e) => println!("ERROR: {e}"),
            Ok(p) if !process::running(&cfg.pid_file, p) => println!("ERROR: no process with PID={p}"),
            Ok(p) => {
                let sig = match cmd {
                    "stop" => process::signal::TERM,
                    "reload" => cfg.reload_signal(),
                    _ => cfg.reopen_signal,
                };
                if let Err(e) = process::send(p, sig) {
                    println!("ERROR: {e}");
                    return Some(3);
                }
                if cmd == "reload" {
                    println!("The server reads its configuration again. The result is in the log: {}", cfg.log_file.display());
                }
                if cmd == "stop" {
                    for _ in 0..50 {
                        if !cfg.pid_file.exists() || !process::alive(p) {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
        },
        _ => return None,
    }
    Some(0)
}

#[rustfmt::skip]
fn online(cmd: &str, c: &Call, o: &Opts, cfg: &Config) -> i32 {
    let q = |code: &str, args: &[&str], tail: &str| chan::request(code, args, tail);
    let secs = parse_time(c.get('t')).map(|t| t.to_string()).unwrap_or_default();
    let (net, id, mail, idx) = (c.get('n'), c.get('i'), c.get('e'), c.get('M'));
    let mode = ManagerMode::parse(c.get('m')).map_or(0, |m| m as u8).to_string();
    let level = log_level(c.get('L')).unwrap_or(0).to_string();
    let file = c.get('f');
    let file = if file.is_empty() { String::new() } else {
        std::fs::canonicalize(file).unwrap_or_else(|_| file.into()).to_string_lossy().into_owned()
    };
    let named = |a: &str, b: &str| if file.is_empty() { a.to_owned() } else { format!("{b}\"{}\"", c.get('f')) };
    let (req, what): (Vec<u8>, String) = match cmd {
        "dpid" => (q("00X", &[""], ""), "dpid".into()),
        "uptime" => (q("00R", &[""], ""), "uptime".into()),
        "dstop" => (q("00B", &[""], ""), "stop".into()),
        "dreopenlog" => (q("00M", &[""], ""), "reopen log".into()),
        "list" => (q("00C", &[o.network.as_deref().unwrap_or("")], ""), "List of clients for the whole server".into()),
        "listnet" => (q("00C", &[net], ""), "List of clients for the network".into()),
        "managers" => (q("00r", &[""], ""), "get managers status".into()),
        "threads" => (q("00P", &[""], ""), "Number of client connections on worker threads".into()),
        "memoryreport" => (q("00A", &["", ""], ""), "Memory report".into()),
        "flushdata" => (q("00Q", &[""], ""), "flush data".into()),
        "logtext" => (q("00W", &[c.get('v')], ""), "log text".into()),
        "setloglevel" => (q("00b", &["", &level], ""), "log level".into()),
        "setloglevelnet" => (q("00b", &[net, &level], ""), "network log level".into()),
        "dservmanmode" => (q("00N", &[], &format!("0{mode}")), "server manager mode".into()),
        "dnetmanmode" => (q("00O", &[net], &mode), "network manager mode".into()),
        "dsetmanpassidx" => (q("001", &[idx, c.get('p')], ""), "Set password for manager by index".into()),
        "dsetmanemailidx" => (q("00d", &[idx, mail], ""), "Set email for manager by index".into()),
        "dsetmanpassaddr" => (q("002", &[c.get('a'), c.get('p')], ""), "Set password for manager".into()),
        "dsetmanpassaddremail" => (q("00c", &[c.get('a'), mail, c.get('p')], ""), "Set password for manager".into()),
        "dsetloglevelmanidx" => (q("00p", &[], &format!("0{idx}{:0>2}", c.get('N'))), "Set manager log level".into()),
        "managerauthenable" => (q("00s", &[], &format!("{idx}1")), "Enable manager auth by index".into()),
        "managerauthdisable" => (q("00s", &[], &format!("{idx}0")), "Disable manager auth by index".into()),
        "disconnectmanidx" => (q("00Y", &[], &format!("0{idx}")), "disconnect manager by index".into()),
        "disconnectmanaddr" => (q("00Z", &[c.get('a'), "0"], ""), "disconnect manager by address".into()),
        "drereadall" => (q("009", &[""], ""), "Reread all default files".into()),
        "drereadadmins" | "frereadadmins" => (q("003", &[&file], ""), named("Reread default list of admins", "Reread list of admins ")),
        "drereadmutes" | "frereadmutes" => (q("004", &[&file], ""), named("Reread default list of muted clients", "Reread list of muted clients: ")),
        "drereadblocks" | "frereadblocks" => (q("005", &[&file], ""), named("Reread default list of blocked clients", "Read list of blocked clients: ")),
        "drereadrights" | "frereadrights" => (q("006", &[&file], ""), named("Reread default list of rights", "Read list of rights: ")),
        "drereadmodes" | "frereadmodes" => (q("007", &[&file], ""), named("Reread default list of modes", "Read list of modes: ")),
        "drereadnotices" | "frereadnotices" => (q("008", &[&file], ""), named("Reread default list of notices", "Read list of notices: ")),
        "drereadintflags" | "frereadintflags" => (q("00t", &[&file], ""), named("Reread default internal flags file", "Reread internal flags file ")),
        "mute" => (q("00D", &[net, "", id], "1"), "Mute client".into()),
        "unmute" => (q("00D", &[net, "", id], "0"), "Unmute client".into()),
        "mutetemp" => (q("00D", &[net, &secs, id], "1"), "Temporary mute client".into()),
        "block" => (q("00E", &[net, "", id], "1"), "Block client".into()),
        "unblock" => (q("00E", &[net, "", id], "0"), "Unblock client".into()),
        "blocktemp" => (q("00E", &[net, &secs, id], "1"), "Temporary block client".into()),
        "adminadd" => (q("00F", &[net, id], "1"), "Admin add".into()),
        "admindel" => (q("00F", &[net, id], "0"), "Admin delete".into()),
        "rightadd" => (q("00G", &[net, mail], "1"), "Right add".into()),
        "rightdel" => (q("00G", &[net, mail], "0"), "Right delete".into()),
        "rightmark" => (q("00H", &[net, mail], "1"), "Right mark".into()),
        "rightunmark" => (q("00H", &[net, mail], "0"), "Right unmark".into()),
        "noticeset" => (q("00I", &[net, crate::store::truncate(c.get('v'), 500)], ""), "set access info notice".into()),
        "noticeclear" => (q("00J", &[net], ""), "clear access info notice".into()),
        "connenable" => (q("00K", &[net], "1"), "Enable to connect listed only".into()),
        "conndisable" => (q("00K", &[net], "0"), "Disable to connect listed only".into()),
        "connstatus" => (q("00K", &[net], "?"), "conn status".into()),
        "talkenable" => (q("00L", &[net], "1"), "Enable to speak marked only".into()),
        "talkdisable" => (q("00L", &[net], "0"), "Disable to speak marked only".into()),
        "talkstatus" => (q("00L", &[net], "?"), "talk status".into()),
        "move" => (q("00S", &[id, net, c.get('o'), "0"], ""), "move client".into()),
        "movetemp" => (q("00S", &[id, net, c.get('o'), &secs], ""), "temp move client".into()),
        "disconnectclient" => (q("00T", &[net, id], ""), "disconnect client".into()),
        "disconnectnet" => (q("00T", &[net, ""], ""), "disconnect network".into()),
        "disconnectall" => (q("00T", &["", ""], ""), "disconnect all".into()),
        "setintflags" => (q("00i:01", &[id, net, c.get('F')], ""), "Set/clear internal client flags".into()),
        "clearintflags" => (q("00i:00", &[id, net, c.get('F')], ""), "Set/clear internal client flags".into()),
        "getintflags" => (q("00i:02", &[id, net], ""), "getintflags".into()),
        "listintflags" => (b"00i:03\r\n".to_vec(), "listintflags".into()),
        "reload" => (q("00z", &[""], ""), "reload configuration".into()),
        "sendhugesound" => (q("00m", &[id, net], ""), "send huge sound".into()),
        _ => return 1,
    };
    // `00i` carries its sub-code after the colon.
    let req = if req.starts_with(b"00i:") && req.get(6) == Some(&b':') {
        [&req[..6], &req[7..]].concat()
    } else { req };
    let lines = match chan::call(local_ip(cfg.command_ip), cfg.command_port, &req) {
        Ok(l) => l,
        Err(e) => {
            println!("ERROR: {what}: {e}");
            return ChanError::exit_code(&e);
        }
    };
    match cmd {
        "list" | "listnet" => match format_list(&lines, o, cfg) {
            Some(text) => {
                let raw = match &cfg.system_charset {
                    Some(cs) if !o.utf8 => cs.encode(&text),
                    _ => text.into_bytes(),
                };
                use std::io::Write;
                let _ = std::io::stdout().write_all(&raw);
            }
            None => { println!("ERROR: {what}: Unknown answer"); return 3; }
        },
        "threads" => for (i, l) in lines.iter().enumerate() {
            println!("Working thread #{i}: {} connection(s)", String::from_utf8_lossy(l));
        },
        "getintflags" if lines.iter().all(Vec::is_empty) => println!("No any internal flags are set"),
        _ => for l in &lines { println!("{}", String::from_utf8_lossy(l)); },
    }
    0
}

pub fn attributes(st: u8, role: u8, f: &str, g: &str) -> String {
    let status = ['a', 'n', 'g', 'g'][usize::from(st & 3)];
    let kind = ['C', 'G', 'P', 'P'][usize::from(st >> 4 & 3)];
    let b = |on: bool, c: char| if on { c } else { '.' };
    let role = ['.', 'A', 'N', 'S'][usize::from(role & 3)];
    format!("{status}{kind}{}{}{role}/{f}/{g}", b(st & 8 != 0, 'M'), b(st & 4 != 0, 'L'))
}

fn format_list(lines: &[Vec<u8>], o: &Opts, cfg: &Config) -> Option<String> {
    let deli = o.deli.unwrap_or(cfg.list_delimiter).to_string();
    let mut out = String::new();
    let mut it = lines.iter();
    while let Some(head) = it.next() {
        let mut a = Args(head);
        let room = a.str()?;
        let cs_name = a.str()?;
        let parrot = a.str()?;
        let cs = Charset::new(cs_name);
        let n: usize = std::str::from_utf8(it.next()?).ok()?.parse().ok()?;
        let statics: Vec<_> = it.by_ref().take(n).collect();
        let dynamics: Vec<_> = it.by_ref().take(n).collect();
        if dynamics.len() != n {
            return None;
        }
        let mut rows = Vec::new();
        for (s, d) in statics.iter().zip(dynamics) {
            let st = u8::from_str_radix(std::str::from_utf8(s.get(..2)?).ok()?, 16).ok()?;
            let mut a = Args(&s[2..]);
            let mut f: [String; 9] = Default::default();
            while let Some(tag) = a.byte() {
                let raw = a.bytes()?;
                let v = match &cs {
                    Some(cs) if st & 0x80 == 0 => cs.decode(raw),
                    _ => String::from_utf8_lossy(raw).into_owned(),
                };
                *f.get_mut(usize::from(tag.wrapping_sub(b'0')))? = v;
            }
            if f[8] == parrot {
                continue;
            }
            let mut a = Args(d);
            let role = a.byte()?.wrapping_sub(b'0');
            let (addr, email) = (a.str()?, a.str()?);
            if a.0.get(..2)? != b"04" {
                return None;
            }
            a.0 = &a.0[2..];
            let mids = (0..4)
                .map(|i| a.str().map(|m| (i, m)))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .filter(|(_, m)| !m.is_empty())
                .map(|(i, m)| format!("{i}={m}"))
                .collect::<Vec<_>>()
                .join(",");
            let (x, y) = (a.str()?, a.str()?);
            let [_, _, call, band, desc, country, city, _, id] = f;
            let mut row = vec![call, city, band, desc, country];
            if o.email { row.push(email.into()); }
            if o.ip { row.push(addr.into()); }
            if o.id { row.push(id); }
            if o.managers { row.push(mids); }
            if o.proto { row.push(attributes(st, role, x, y)); }
            rows.push(row.join(&deli));
        }
        if rows.is_empty() && !o.empty {
            continue;
        }
        if o.flat {
            for r in rows { out.push_str(&format!("{room}{deli}{r}\n")); }
        } else {
            out.push_str(&format!("{room}:\n"));
            for r in rows { out.push_str(&format!("    {r}\n")); }
        }
    }
    // Terminal control sequences in client supplied text must not reach the console.
    Some(out.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect())
}

/// Prepares the start with the assistant on the web page.
fn setup(path: &Path) -> Result<(), String> {
    let starter = || {
        let rooms = path.with_file_name("networks.cfg");
        if !rooms.exists() {
            let write = || frn_common::fsutil::create_private(&rooms)?.write_all(networks::BUILTIN.as_bytes());
            write().map_err(|e| format!("{}: {e}", rooms.display()))?;
        }
        crate::config::starter(path)
    };
    let load = |p: &Path| {
        let c = Config::load(p)?;
        load_rooms(&c)?;
        Ok(c.web)
    };
    println!("{}", frn_web::setup::prepare(path, starter, load)?);
    Ok(())
}

pub fn load_rooms(cfg: &Config) -> Result<(Vec<networks::RoomConfig>, Vec<String>), String> {
    let p = cfg.networks_file.display();
    let mut notes = Vec::new();
    let rooms = match std::fs::read(&cfg.networks_file) {
        Err(e) => return Err(format!("Network file \"{p}\": {e}")),
        Ok(b) => match networks::parse(&String::from_utf8_lossy(&b), cfg) {
            Ok(r) => r,
            Err(e) if e.contains("duplicates") => {
                notes.push(format!("ERROR: Read networks: Network file \"{p}\": {e}"));
                Vec::new()
            }
            Err(e) => return Err(format!("Network file \"{p}\": {e}")),
        },
    };
    if rooms.is_empty() {
        notes.push("WARNING: Networks: No networks found: use simple set of networks".into());
        return Ok((networks::builtin(cfg), notes));
    }
    notes.push(format!("List of networks is loaded: {p}"));
    Ok((rooms, notes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn list_matches_original() {
        let lines: Vec<Vec<u8>> = [
            "04Room0CWINDOWS-125218chXunH2dwinSkhpA6JnsXwge", "1",
            "10505Italy608Rome - x303433208AAA, Joe818ZOmjVQQM7kpRAa6FnqSGlA9J404desc",
            "00F127.0.0.1:4198006a@b.it0405IDENT0000000A..........05.....",
        ].iter().map(|s| s.as_bytes().to_vec()).collect();
        let ini = Ini::parse("[Server]\nPresentServerPort=1\nServerOwnerEMail=a@b.c\n");
        let cfg = Config::from_ini(&ini, Path::new("x")).unwrap();
        let mut o = Opts::default();
        assert_eq!(format_list(&lines, &o, &cfg).unwrap(), "Room:\n    AAA, Joe;Rome - x;433;desc;Italy\n");
        (o.email, o.ip, o.id, o.managers, o.proto, o.flat) = (true, true, true, true, true, true);
        assert_eq!(
            format_list(&lines, &o, &cfg).unwrap(),
            "Room;AAA, Joe;Rome - x;433;desc;Italy;a@b.it;127.0.0.1:41980;ZOmjVQQM7kpRAa6FnqSGlA9J;0=IDENT;aG.../........../.....\n"
        );
    }
    #[test]
    fn option_parsing() {
        let a = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let (o, p) = parse_opts(&a("-lfr , list --cfg=x.ini")).unwrap();
        assert!(o.flat && o.email && o.deli == Some(',') && o.config.as_deref() == Some("x.ini"));
        assert_eq!(p, ["list"]);
        assert!(parse_opts(&a("--bogus")).is_err() && parse_opts(&a("-c")).is_err());
        assert_eq!((log_level("log"), log_level("9"), log_level("zz")), (Some(4), Some(7), None));
    }
}
