//! Command line: offline commands, measurements and requests to the running
//! client.
use crate::{
    audio::{self, Audio},
    config::{self, Config},
    core::Wires,
    dsp::{peak, Chain},
    files, lists, manager,
    net::packed_int,
    radio::{self, Wire},
};
use frn_common::{
    chan,
    ini::Ini,
    process,
    value::{parse_char, parse_time},
};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

const HELP: &str = include_str!("help.txt");

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Debug,
    Run,
    Daemon,
}

pub struct StartRequest {
    pub mode: Mode,
    pub config: PathBuf,
    pub pid_file: bool,
}

pub enum Outcome {
    Exit(i32),
    Start(StartRequest),
}

pub fn version_lines() -> [String; 2] {
    [crate::VERSION.into(), "Rust reimplementation of the AlterFRN client (original: alterfrn.ucoz.ru)".into()]
}

/// Name, parameters (`t` time, `*` anything) and other spellings.
const COMMANDS: &[(&str, &str, &[&str])] = &[
    ("debug", "", &[]),
    ("run", "", &["nostdout"]),
    ("daemon", "", &["deamon", "demon"]),
    ("help", "", &[]),
    ("version", "", &["revision", "vers", "ver", "rev"]),
    ("pid", "", &[]),
    ("stop", "", &[]),
    ("reopenlog", "", &["reopenlogfile"]),
    ("deletepidfile", "", &[]),
    ("pidfilename", "", &[]),
    ("logfilename", "", &[]),
    ("dynpassfilename", "", &["dynpasswordfilename", "dynamicpassfilename", "dynamicpasswordfilename"]),
    ("backupfilename", "", &["backupserverfilename"]),
    ("serverid", "*", &["clientid"]),
    ("setauthpass", "*", &[]),
    ("setmanager", "**", &[]),
    ("register", "", &[]),
    ("dynpass", "", &[]),
    ("down", "", &[]),
    ("getparameter", "**", &["getparam", "parameterget", "paramget"]),
    ("setparameter", "***", &["parameterset", "paramset"]),
    ("deleteparameter", "**", &["delparameter", "delparam", "deleteparam", "parameterdel", "paramdel", "parameterdelete", "paramdelete"]),
    ("clearparameter", "**", &["parameterclear", "parameterclr", "paramclear", "paramclr", "clrparameter", "clearparam", "clrparam"]),
    ("carrieron", "", &["caron", "carron", "oncar", "oncarr", "oncarrier"]),
    ("carrieroff", "", &["caroff", "offcar", "offcarrier"]),
    ("public", "*", &[]),
    ("private", "**", &[]),
    ("logtext", "*", &[]),
    ("buffers", "", &[]),
    ("disconnect", "", &[]),
    ("uptime", "", &[]),
    ("dpid", "", &[]),
    ("dstop", "", &[]),
    ("dreopenlog", "", &["dreopenlogfile"]),
    ("reload", "", &[]),
    ("list", "", &["listall", "alllist", "listnet", "netlist"]),
    ("networks", "", &["rooms", "nets"]),
    ("network", "", &["room", "net"]),
    ("workstart", "", &["startwork"]),
    ("workstop", "", &["stopwork"]),
    ("workstatus", "", &["statuswork"]),
    ("pttenable", "", &["enableptt", "ptton", "onptt"]),
    ("pttdisable", "", &["disableptt", "pttoff", "offptt"]),
    ("pttstatus", "", &["statusptt"]),
    ("cosenable", "", &["enablecos", "coson", "oncos"]),
    ("cosdisable", "", &["disablecos", "cosoff", "offcos"]),
    ("cosstatus", "", &["statuscos"]),
    ("radioenable", "", &["enableradio", "radioon", "onradio"]),
    ("radiodisable", "", &["disableradio", "radiooff", "offradio"]),
    ("radiostatus", "", &["statusradio"]),
    ("connenable", "", &["connectenable", "enableconn", "enableconnect"]),
    ("conndisable", "", &["connectdisable", "disableconn", "disableconnect"]),
    ("connstatus", "", &["connectstatus", "statusconn", "statusconnect"]),
    ("talkenable", "", &["enabletalk"]),
    ("talkdisable", "", &["disabletalk"]),
    ("talkstatus", "", &["statustalk"]),
    ("noticeset", "*", &["setnotice"]),
    ("noticeclear", "", &["clearnotice", "noticeclr", "clrnotice"]),
    ("mute", "*", &[]),
    ("mutetemp", "t*", &["tempmute"]),
    ("unmute", "*", &[]),
    ("block", "*", &[]),
    ("blocktemp", "t*", &["tempblock"]),
    ("unblock", "*", &[]),
    ("move", "**", &["clientmove", "moveclient"]),
    ("movetemp", "t**", &["tempmove", "moveclienttemp", "clientmovetemp", "tempmoveclient", "tempclientmove"]),
    ("rightadd", "*", &["addright"]),
    ("rightdel", "*", &["rightdelete", "delright", "deleteright"]),
    ("rightmark", "*", &["markright"]),
    ("rightunmark", "*", &["unmarkright"]),
    ("adminadd", "*", &["addadmin"]),
    ("admindel", "*", &["admindelete", "deladmin", "deleteadmin"]),
    ("audio", "", &[]),
    ("audioconfig", "", &[]),
    ("inaudio", "", &["inputaudio"]),
    ("outaudio", "", &["outputaudio"]),
    ("radio", "", &[]),
    ("setup", "", &[]),
    ("checkrate", "*", &[]),
    ("checkrateconfig", "", &["checkratecfg"]),
    ("checkinput", "*", &["checkradio"]),
    ("audiolevel", "", &[]),
    ("audiolevelgain", "", &[]),
    ("serverlevel", "", &[]),
    ("audiospeedconfig", "", &["audiospeedcfg"]),
    ("cmdport", "", &["commandport", "portcommand", "portcmd"]),
    ("amplitudeport", "", &["portamplitude", "portamp", "ampport"]),
];

struct Opts {
    config: Option<String>,
    width: usize,
    delimiter: char,
    no_pid: bool,
    help: bool,
}

struct Usage(String);

fn parse(args: &[String]) -> Result<(Opts, Vec<String>), Usage> {
    let mut o = Opts { config: None, width: 66, delimiter: ';', no_pid: false, help: false };
    let mut pos = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if !a.starts_with('-') || a.len() < 2 {
            pos.push(a.clone());
            continue;
        }
        if a == "--" {
            pos.extend(it.cloned());
            break;
        }
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_owned())),
            _ => (a.as_str(), None),
        };
        let mut value = || inline.clone().or_else(|| it.next().cloned()).ok_or(Usage(String::new()));
        match name {
            "-c" | "--cfg" | "--config" => o.config = Some(value()?),
            "-w" | "--width" => {
                let n = value()?.parse::<usize>().ok().filter(|n| (1..=1000).contains(n));
                o.width = n.ok_or(Usage("Invalid width".into()))?;
            }
            "-r" | "--deli" | "--delimiter" => {
                o.delimiter = parse_char(&value()?).ok_or(Usage("Invalid delimiter".into()))?;
            }
            "-p" | "--nopidfile" => o.no_pid = true,
            "-h" | "--help" => o.help = true,
            // Output is always UTF-8 and the audio library prints nothing.
            "-u" | "--utf" | "--utf8" | "-m" | "--meter" | "-9" | "--audio-init-catch-std" => {}
            _ => return Err(Usage(String::new())),
        }
    }
    Ok((o, pos))
}

pub fn run(argv: &[String]) -> Outcome {
    let exe = argv.first().map_or("frn-client", String::as_str);
    match dispatch(exe, argv.get(1..).unwrap_or(&[])) {
        Ok(o) => o,
        Err(Usage(d)) => {
            let sep = if d.is_empty() { "" } else { ": " };
            println!("{}\nERROR: wrong command or flags or parameters{sep}{d}", crate::VERSION);
            println!("Command line format:\n  {exe} [flags ...] command [parameters ...]");
            println!("Use commands \"debug\", \"run\" or \"daemon\" to start the program. Examples:\n  {exe} run\n  {exe} debug");
            println!("Use \"help\" command for full help");
            Outcome::Exit(1)
        }
    }
}

fn fail(code: i32, e: impl std::fmt::Display) -> Outcome {
    println!("ERROR: {e}");
    Outcome::Exit(code)
}

/// The file may be named after the parameters or with a flag; by default it
/// lies next to the program.
fn config_path(last: Option<&String>, flag: Option<&String>) -> Result<PathBuf, Usage> {
    let path = match (last, flag) {
        (Some(_), Some(_)) => return Err(Usage("Ambiguous config file name".into())),
        (Some(c), None) | (None, Some(c)) => PathBuf::from(c),
        (None, None) => {
            let dir = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.to_owned()));
            dir.unwrap_or_default().join(config::DEFAULT_NAME)
        }
    };
    Ok(std::env::current_dir().unwrap_or_default().join(path))
}

fn dispatch(exe: &str, args: &[String]) -> Result<Outcome, Usage> {
    let (o, pos) = parse(args)?;
    let name = match pos.first() {
        Some(n) => n.to_ascii_lowercase(),
        None if o.help => "help".into(),
        None => return Err(Usage(String::new())),
    };
    let found = COMMANDS.iter().find(|(c, _, al)| *c == name || al.contains(&name.as_str()));
    let (cmd, kinds, _) = *found.ok_or(Usage(String::new()))?;
    if o.help || cmd == "help" || cmd == "version" {
        version_lines().iter().for_each(|l| println!("{l}"));
        if cmd != "version" {
            print!("Command line format:\n  {exe} [flags ...] command [parameters ...]\n{}", crate::device_names(HELP));
        }
        return Ok(Outcome::Exit(0));
    }
    let n = kinds.len();
    let rest = &pos[1..];
    if rest.len() < n || rest.len() > n + 1 {
        return Err(Usage(String::new()));
    }
    let mut a: Vec<String> = rest[..n].to_vec();
    for (k, v) in kinds.chars().zip(&mut a) {
        if k == 't' {
            *v = parse_time(v).filter(|t| *t > 0 || cmd != "blocktemp").ok_or(Usage("Invalid time".into()))?.to_string();
        }
    }
    let path = config_path(rest.get(n), o.config.as_ref())?;

    // Commands that need no configuration.
    match cmd {
        "serverid" => {
            println!("{}", frn_common::id::make_id(a[0].as_bytes()));
            return Ok(Outcome::Exit(0));
        }
        "audio" | "inaudio" | "outaudio" | "audioconfig" => {
            list_devices(cmd);
            return Ok(Outcome::Exit(0));
        }
        "radio" => {
            println!("Names of radio interface types and names of their wires for config:\n{}", radio::TYPES);
            let found = radio::found();
            if !found.is_empty() {
                println!("Devices on this computer:");
                for f in found {
                    let label = if f.label.is_empty() { String::new() } else { format!(" ({})", f.label) };
                    println!("  {}{label}{}", f.names[0], if f.allowed { "" } else { " - no permission" });
                }
            }
            return Ok(Outcome::Exit(0));
        }
        "checkrate" => return Ok(check_rates(&a[0], &a[0])),
        "setup" => {
            return Ok(match setup(&path) {
                Ok(()) => Outcome::Start(StartRequest { mode: Mode::Debug, config: path, pid_file: !o.no_pid }),
                Err(e) => fail(2, e),
            });
        }
        _ => {}
    }
    if let Some(r) = edit(cmd, &a, &path) {
        return Ok(r);
    }
    if !path.is_file() {
        let r = fail(2, format!("Configuration file \"{}\" not found", path.display()));
        println!("The command \"setup\" makes a new one");
        return Ok(r);
    }
    let mode = match cmd {
        "debug" => Some(Mode::Debug),
        "run" => Some(Mode::Run),
        "daemon" => Some(Mode::Daemon),
        _ => None,
    };
    if let Some(mode) = mode {
        return Ok(Outcome::Start(StartRequest { mode, config: path, pid_file: !o.no_pid }));
    }
    // Testing the radio's wires must work before everything else is set up.
    let load = if cmd == "checkinput" { Config::load_devices } else { Config::load };
    let cfg = match load(&path) {
        Ok(c) => c,
        Err(e) => return Ok(fail(2, e)),
    };
    if let Some(r) = offline(cmd, &a, &cfg, o.width) {
        return Ok(r);
    }
    if !cfg.command.enabled {
        return Ok(fail(35, "Command channel is disabled: parameter [Command].CommandEnabled"));
    }
    Ok(online(cmd, &a, &cfg, o.delimiter))
}

// ---- configuration file

/// Prepares the start with the assistant on the web page.
fn setup(path: &Path) -> Result<(), String> {
    let device = |capture| audio::suggest(&audio::devices(capture)).map(|d| d.name.clone()).unwrap_or_default();
    let starter = || config::starter(path, &device(true), &device(false));
    println!("{}", frn_web::setup::prepare(path, starter, |p| Config::load(p).map(|c| c.web))?);
    Ok(())
}

fn edit(cmd: &str, a: &[String], path: &Path) -> Option<Outcome> {
    let known = ["getparameter", "setparameter", "clearparameter", "deleteparameter", "setauthpass", "setmanager"];
    if !known.contains(&cmd) {
        return None;
    }
    let _file = frn_common::fsutil::lock_folder(path, std::time::Duration::from_secs(1));
    let mut ini = match Ini::load(path) {
        Ok(i) => i,
        Err(e) => {
            let t = e.to_string();
            let t = t.split(" (os error").next().unwrap_or("");
            let n = e.raw_os_error().unwrap_or(0);
            return Some(fail(2, format!("error [{n}] of opening file \"{}\": {t}", path.display())));
        }
    };
    if cmd == "getparameter" {
        if let Some(v) = ini.get(&a[0], &a[1]) {
            println!("{v}");
        }
        return Some(Outcome::Exit(0));
    }
    let r = match cmd {
        "setparameter" => ini.set(&a[0], &a[1], &a[2]),
        "clearparameter" => ini.set(&a[0], &a[1], ""),
        "deleteparameter" => {
            ini.delete(&a[0], &a[1]);
            Ok(())
        }
        "setauthpass" => ini.set("Auth", "Password", &a[0]),
        _ if frn_common::value::parse_port(&a[1]).is_none() => Err("Invalid port"),
        _ => ini.set("Manager", "ManagerAddress", &a[0]).and_then(|()| ini.set("Manager", "ManagerPort", &a[1])),
    };
    Some(match r.map_err(str::to_owned).and_then(|()| ini.save(path).map_err(|e| e.to_string())) {
        Ok(()) => Outcome::Exit(0),
        Err(e) => fail(3, e),
    })
}

// ---- commands without the running client

fn offline(cmd: &str, a: &[String], cfg: &Config, width: usize) -> Option<Outcome> {
    let s = &cfg.system;
    // Without a running client there is nobody to tell, which is no error.
    let signal = |sig: i32| -> Result<i32, Outcome> {
        let pid = process::read_pid(&s.pid_file).map_err(|e| fail(5, e))?;
        if process::running(&s.pid_file, pid) {
            let _ = process::send(pid, sig);
        }
        Ok(pid)
    };
    let show = |p: &Path| {
        println!("{}", p.display());
        Outcome::Exit(0)
    };
    Some(match cmd {
        "pidfilename" => show(&s.pid_file),
        "logfilename" => show(&s.log_file),
        "dynpassfilename" => show(&s.dynpass_file),
        "backupfilename" => show(&s.backup_file),
        "cmdport" => {
            println!("{}", cfg.command.port);
            Outcome::Exit(0)
        }
        "amplitudeport" => {
            println!("{}", cfg.command.amplitude_port);
            Outcome::Exit(0)
        }
        "pid" => match process::read_pid(&s.pid_file) {
            Ok(p) => {
                println!("{p}");
                Outcome::Exit(0)
            }
            Err(e) => fail(5, e),
        },
        "deletepidfile" => {
            let _ = std::fs::remove_file(&s.pid_file);
            Outcome::Exit(0)
        }
        "reopenlog" => signal(s.reopen_signal).map_or_else(|e| e, |_| Outcome::Exit(0)),
        "reload" if !cfg.command.enabled => signal(s.reload_signal()).map_or_else(
            |e| e,
            |pid| {
                if !process::running(&s.pid_file, pid) {
                    return fail(5, format!("no process with PID={pid}"));
                }
                println!("The client reads its configuration again. The result is in the log: {}", s.log_file.display());
                Outcome::Exit(0)
            },
        ),
        "stop" => match signal(process::signal::TERM) {
            Err(e) => e,
            Ok(pid) => {
                let until = Instant::now() + Duration::from_secs(5);
                while process::alive(pid) && s.pid_file.exists() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(30));
                }
                Outcome::Exit(0)
            }
        },
        "down" => match Wires::open(cfg) {
            Ok(mut w) => {
                w.all_off();
                Outcome::Exit(0)
            }
            Err(e) => fail(2, e),
        },
        "register" | "dynpass" => match manager::request(cfg, cmd == "register", |l| println!("{l}")) {
            Ok(manager::Outcome::Registered) => {
                println!("A new static password was sent to the email: {}", cfg.auth.email);
                Outcome::Exit(0)
            }
            Ok(manager::Outcome::Password(p)) => {
                println!("Got dynamic password");
                match files::save_dynamic_password(cfg, &cfg.server.main.address, &p) {
                    Ok(()) => {
                        println!("New dynamic password is saved");
                        Outcome::Exit(0)
                    }
                    Err(e) => fail(3, e),
                }
            }
            Err((e, rc)) => fail(rc, e),
        },
        "checkrateconfig" => check_rates(&cfg.audio.input.device, &cfg.audio.output.device),
        "audiospeedconfig" => speed(cfg),
        "audiolevel" | "audiolevelgain" | "serverlevel" => levels(cmd, cfg, width),
        "checkinput" => check_input(&a[0], cfg),
        _ => return None,
    })
}

fn list_devices(cmd: &str) {
    let show = |capture: bool, prefix: &str| {
        audio::devices(capture).iter().for_each(|d| println!("{prefix}{}", d.name));
    };
    match cmd {
        "inaudio" => show(true, ""),
        "outaudio" => show(false, ""),
        "audio" => {
            println!("[AUDIO INPUT DEVICES]");
            show(true, "");
            println!("\n[AUDIO OUTPUT DEVICES]");
            show(false, "");
        }
        _ => {
            println!("#\n#\n[INPUT_AUDIO_DEVICES_LIST]");
            show(true, "InDevice=");
            println!("#\n#\n#\n[OUTPUT_AUDIO_DEVICES_LIST]");
            show(false, "OutDevice=");
            println!("#");
        }
    }
}

fn check_rates(input: &str, output: &str) -> Outcome {
    let mut rc = 0;
    for (dev, capture, what) in [(input, true, "Input"), (output, false, "Output")] {
        match audio::rates(dev, capture) {
            Some(r) => {
                println!("{what} sample rates for: {dev}");
                r.iter().for_each(|r| println!(" {r:>5}"));
            }
            None => {
                println!("ERROR: {what} audio device not found: {dev}");
                rc = 3;
            }
        }
    }
    Outcome::Exit(rc)
}

/// Starts recording and hands every event to `f` until it returns a result.
fn listen(cfg: &Config, mut f: impl FnMut(&Audio, audio::Event) -> Option<Outcome>) -> Outcome {
    let (tx, rx) = mpsc::sync_channel(64);
    let a = Audio::start(cfg.audio.clone(), None, move |e| tx.send(e).is_ok());
    for e in rx {
        if let Some(o) = f(&a, e) {
            return o;
        }
    }
    Outcome::Exit(3)
}

fn audio_error(e: &audio::Event) -> Option<Outcome> {
    match e {
        audio::Event::Error(t) if !t.starts_with("WARNING") => Some(fail(3, format!("AUDIO: {t}"))),
        _ => None,
    }
}

fn levels(cmd: &str, cfg: &Config, width: usize) -> Outcome {
    let mut cfg = cfg.clone();
    if cmd == "audiolevel" {
        cfg.audio.input.gain = 1.0;
    }
    let mut chain = if cmd == "serverlevel" { Chain::new(&cfg.audio.input) } else { Chain::default() };
    let (mut top, mut n) = (0.0f32, 0);
    listen(&cfg, |_, e| {
        if let audio::Event::Captured(mut b) = e {
            chain.run(&mut b);
            top = top.max(peak(&*b));
            n += 1;
            if n == cfg.audio.input.factor {
                let x = (top as usize * width / 32_767).min(width);
                println!("{:>7}  |{}{}|", top as i32, "X".repeat(x), ".".repeat(width - x));
                (top, n) = (0.0, 0);
            }
            return None;
        }
        audio_error(&e)
    })
}

fn check_input(spec: &str, cfg: &Config) -> Outcome {
    let mut w = match Wire::parse(spec, "COS", false, cfg.base_dir()) {
        Ok(w) => w,
        Err(e) => return fail(3, format!("RADIO: Invalid radio interface configuration: \"{spec}\": {e}")),
    };
    w.get();
    if let Some(e) = w.error.take() {
        return fail(3, format!("RADIO: {e}"));
    }
    let name = spec.split(':').nth(2).filter(|s| !s.is_empty()).unwrap_or(spec.split(':').next().unwrap_or("")).to_owned();
    listen(cfg, |_, e| {
        if let audio::Event::Captured(b) = e {
            let on = match w.vox() {
                Some(n) => peak(&*b) >= n,
                None => w.get(),
            };
            let t = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
            println!("{t}: {}", if on { name.clone() } else { "_".repeat(name.chars().count()) });
            return None;
        }
        audio_error(&e)
    })
}

fn speed(cfg: &Config) -> Outcome {
    let begin = Instant::now();
    println!("Capture device name: {}", cfg.audio.input.device);
    let ms = |t: Instant| t.elapsed().as_millis();
    let mut stage = 0;
    let mut mark = begin;
    listen(cfg, |a, e| {
        match (&e, stage) {
            (audio::Event::Captured(_), 0) => {
                println!(" Capture start time (ms): {}", ms(begin).saturating_sub(40));
                mark = Instant::now();
                a.send(audio::Cmd::Play(1));
                stage = 1;
            }
            (audio::Event::Need(_), 1) => {
                println!("Playback device name: {}", cfg.audio.output.device);
                println!(" Playback start time (ms): {}", ms(mark));
                a.send(audio::Cmd::Blocks(vec![crate::dsp::SILENT; 5]));
                stage = 2;
            }
            (audio::Event::Need(_), 2) => {
                mark = Instant::now();
                a.send(audio::Cmd::Finish);
                stage = 3;
            }
            (audio::Event::Drained(_), _) => {
                println!(" Playback stop time (ms): {}", ms(mark));
                return Some(Outcome::Exit(0));
            }
            _ => {}
        }
        audio_error(&e)
    })
}

// ---- commands for the running client

fn online(cmd: &str, a: &[String], cfg: &Config, deli: char) -> Outcome {
    let plain = |code: &str, tail: &str| chan::request(code, &[], tail);
    let who = |code: &str, time: &str, id: &str, on: &str| chan::request(code, &["", time, id], on);
    let list = |code: &str, v: &str, on: &str| chan::request(code, &["", v], on);
    let moving = |time: &str, id: &str, net: &str| {
        chan::request("00S", &[id, "", net], &packed_int(time.parse().unwrap_or(0)))
    };
    let switch = |code: &str, v: &str| chan::request(code, &[""], v);
    let (r, what) = match cmd {
        "buffers" => (plain("00n", "00"), "buffers"),
        "network" => (plain("00f", "00"), "network"),
        "networks" => (plain("00g", "00"), "networks"),
        "list" => (plain("00C", "00"), "list"),
        "uptime" => (plain("00R", "00"), "uptime"),
        "dpid" => (plain("00X", "00"), "pid"),
        "dreopenlog" => (plain("00M", "00"), "reopen log"),
        "dstop" => (plain("00B", "00"), "stop"),
        "reload" => (plain("00z", "00"), "reload"),
        "disconnect" => (plain("00T", "0000"), "disconnect"),
        "logtext" => (chan::request("00W", &[&a[0]], ""), "log text"),
        "workstop" => (plain("00h", "00"), "work stop"),
        "workstart" => (plain("00h", "01"), "work start"),
        "workstatus" => (plain("00h", "02"), "work status"),
        "carrieroff" => (plain("00a", "00"), "carrier off"),
        "carrieron" => (plain("00a", "01"), "carrier on"),
        "pttstatus" => (plain("00e", "01"), "ptt status"),
        "cosstatus" => (plain("00e", "02"), "cos status"),
        "radiostatus" => (plain("00e", "03"), "radio status"),
        "pttenable" => (plain("00e", "41"), "ptt enable"),
        "cosenable" => (plain("00e", "42"), "cos enable"),
        "radioenable" => (plain("00e", "43"), "radio enable"),
        "pttdisable" => (plain("00e", "81"), "ptt disable"),
        "cosdisable" => (plain("00e", "82"), "cos disable"),
        "radiodisable" => (plain("00e", "83"), "radio disable"),
        "public" => (chan::request("00U", &["", "", &a[0]], ""), "send public message"),
        "private" => (chan::request("00U", &["", &a[0], &a[1]], ""), "send private message"),
        "mute" => (who("00D", "", &a[0], "1"), "mute"),
        "mutetemp" => (who("00D", &a[0], &a[1], "1"), "mute temp"),
        "unmute" => (who("00D", "", &a[0], "0"), "unmute"),
        "block" => (who("00E", "", &a[0], "1"), "block"),
        "blocktemp" => (who("00E", &a[0], &a[1], "1"), "block temp"),
        "unblock" => (who("00E", "", &a[0], "0"), "unblock"),
        "adminadd" => (list("00F", &a[0], "1"), "admin add"),
        "admindel" => (list("00F", &a[0], "0"), "admin del"),
        "rightadd" => (list("00G", &a[0], "1"), "right add"),
        "rightdel" => (list("00G", &a[0], "0"), "right del"),
        "rightmark" => (list("00H", &a[0], "1"), "right mark"),
        "rightunmark" => (list("00H", &a[0], "0"), "right unmark"),
        "noticeset" => (list("00I", &a[0], ""), "notice set"),
        "noticeclear" => (plain("00J", "00"), "notice clear"),
        "connenable" => (switch("00K", "1"), "conn enable"),
        "conndisable" => (switch("00K", "0"), "conn disable"),
        "connstatus" => (switch("00K", "?"), "conn status"),
        "talkenable" => (switch("00L", "1"), "talk enable"),
        "talkdisable" => (switch("00L", "0"), "talk disable"),
        "talkstatus" => (switch("00L", "?"), "talk status"),
        "move" => (moving("0", &a[0], &a[1]), "move"),
        "movetemp" => (moving(&a[0], &a[1], &a[2]), "move temp"),
        _ => return fail(20, "Not supported"),
    };
    // IPv4 first when it is preferred and served.
    let (v4, v6) = (cfg.command.listen.v4(), cfg.command.listen.v6());
    let ip: std::net::IpAddr = if v4 && (cfg.command.prefer_ipv4 || !v6) {
        std::net::Ipv4Addr::LOCALHOST.into()
    } else {
        std::net::Ipv6Addr::LOCALHOST.into()
    };
    match chan::call(ip, cfg.command.port, &r) {
        Ok(lines) => {
            for l in lines {
                if cmd == "list" {
                    if let Some(p) = lists::person_v1(&l) {
                        let m = if p.muted { "M" } else { "" };
                        let f = [p.status_code(), m, "", &p.callsign, &p.city, &p.band, &p.description, &p.country, &p.id];
                        println!("{}", f.join(&deli.to_string()));
                    }
                } else {
                    println!("{}", String::from_utf8_lossy(&l));
                }
            }
            Outcome::Exit(0)
        }
        Err(e) => fail(e.exit_code(), format!("{what}: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requests_match_original() {
        assert_eq!(chan::request("00D", &["", "600", "I"], "1"), b"00D:000360001I1\r\n");
        assert_eq!(chan::request("00S", &["ID", "", "Room"], &packed_int(600)), b"00S:02ID0004Room820258\r\n");
        assert_eq!(chan::request("00K", &[""], "?"), b"00K:00?\r\n");
    }
    #[test]
    fn names_are_unique() {
        let mut all: Vec<&str> = COMMANDS.iter().flat_map(|c| c.2.iter().copied().chain([c.0])).collect();
        let n = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), n);
    }
}
