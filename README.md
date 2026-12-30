# FRN server and client in Rust

Rewrites of the AlterFRN console server (r7348) and console client (r7920) for the
Free Radio Network. Both read the original configuration files, use the original data
files and accept the original command lines.

| program | configuration | start |
|---|---|---|
| `frn-server` | `server.ini`, `networks.cfg`, `intflags.cfg` | `frn-server run server.ini` |
| `frn-client` | `frnconsole.cfg.unix`, on Windows `frnconsole.cfg` | `frn-client run frnconsole.cfg.unix` |

The [releases](https://github.com/lupettohf/rustfrn/releases) contain both programs for Linux on x86_64, arm64 and armv7 (Raspberry Pi 2 and
later, 32 bit). They need glibc 2.35, as in Debian 12, Raspberry Pi OS 12 or Ubuntu 22.04, and
the client needs ALSA (`libasound2`). Both are also there for Windows, see [below](#windows).

To build them: `cargo build --release` (the client needs the ALSA development files). The
programs are written to `target/release/`.

### First start

`frn-client setup` or `frn-server setup server.ini` is for everybody who has no configuration yet. It
writes one (the client next to the program, the server into the current folder) and prints the address
of a web page and its password. The page leads through the rest: station, account, sound card and radio
control; or owner, rooms and system manager. Until that is finished, the client connects nowhere and
the server lets nobody in.

On Windows, double-click `setup-client.cmd` or `setup-server.cmd`, afterwards `start-client.cmd` or
`start-server.cmd`. The window has to stay open.

A configuration that is already complete stays as it is. The same page is always there under
*Settings*, *Setup assistant*.

On a computer without a screen, such as a Raspberry Pi, open the page from another one through SSH:
`ssh -L 8022:127.0.0.1:8022 user@address` (server: 8024), then `http://127.0.0.1:8022` there.

### Sound cards and radio interfaces

The web page lists what is connected: sound cards, serial ports, and CM108 chips and compatible ones
(C-Media, SSS, All-In-One-Cable). It only reads their names, because opening a serial port can switch a
transmitter on. `frn-client audio` and `frn-client radio` show the same in the terminal. On Linux a
user needs permission for them:

- sound and serial ports: `sudo usermod -aG audio,dialout $USER`, then log in again. On Arch Linux the
  second group is called `uucp`.
- CM108: put this line into `/etc/udev/rules.d/99-cm108.rules`, then connect the device again
  (SSS: `0c76`, All-In-One-Cable: `1209` instead of `0d8c`):

```
KERNEL=="hidraw*", ATTRS{idVendor}=="0d8c", MODE="0660", GROUP="audio"
```

### Radios with RadioFoundry

Radios with the [RadioFoundry](https://radiofoundry.org) firmware need no sound card and no wires for
PTT and COS: everything goes through the USB cable, in FM as well as DMR.

1. The firmware needs *Audio linking (USRP over UDP)*. It is in the standard build for the DM-1701 and
   Retevis RT84; others need a custom build, and some carry only DMR. Radios that connect through a
   programming cable (PPP) do not work yet.
2. On the radio, choose *Tools*, *USB network*, *Switch USB to network*, and an FM channel.
3. In the page of the client, under *Sound*, choose *Radio with RadioFoundry*. That also sets PTT and COS.

In the configuration file:

```
[Audio]
InDevice=USRP:auto
OutDevice=USRP:auto
[Radio]
PTT=USRP:auto:PTT:N
COS=USRP:auto:COS:N
```

The computer must be connected to the radio directly. With several radios, write the address of one instead of `auto`, such as `USRP:12.152.116.66`. The
address of a radio with a fixed one, such as `192.168.10.1`, can only be set in the file. Do not turn
the volume of the radio to zero: on some models the client hears nothing then. The radio ends a
transmission after 3 minutes, so the client pauses shortly before that, even if `PttMaxTime` is longer.

**Status:** new. Tested with a simulated radio only.

### Commands

`debug` prints the log to the terminal, `run` writes it to the log file, `daemon` goes to the
background. `help` lists all commands. Both programs also have `reload`: it reads the
configuration files again and applies them without a restart; if anything in them is invalid,
nothing changes. Without the command channel (`CommandEnabled=No`) it finds the program through its
PID file, and the result is in the log.

Relative paths of the server count from the program's folder if the configuration file is there
too, like in the original, otherwise from the current folder. `DataDir` moves only the `*.dat`
files.

## Differences from the originals

Everything in the shipped configuration files is understood. These settings have no effect:

- server: `CommandPreferIPv4`. `ConnectScript` is accepted but never run, as in the original.
- client: `LogCache`, `ReInitAudioEngine` (the sound device is opened again whenever it fails),
  `ProxyCharsetName` and other undocumented switches for diagnosis. `LoopDetection*`, `RxDelay`,
  `TxDelay`, `ExtKeep*`, `SkipShortTime`, `TempDir`, `ThreadPriority` and `LogKeepalive` do nothing
  in the original either.

What behaves differently on purpose:

- Passwords are masked in the log, and new files can be read only by their owner and group.
- Changed settings and `intflags.cfg` take effect without disconnecting anybody where possible.
- The client has its own built-in service sounds. Sounds of your own work as before.
- The client gives up receiving after 10 seconds without the server's end marker, and the
  transmitter has a longest time (`PttMaxTime`).
- Errors of the originals are not repeated: `adminsfilename`, `managers` and `disconnectmanaddr` do
  what the help says, a file with one bad line does not stop the server, and an old PID file does
  not prevent the start.
- The original client knows the words `getvar`, `setvar`, `vars` and `showcmds`, but they do nothing
  there: it refuses the first three as wrong commands and crashes at the last. This client refuses
  all four.
- Capital letters outside ASCII in server names work; the originals encode them wrongly.

## Windows

`frn-server.exe` and `frn-client.exe` run on 64-bit Windows 10 and later and need no installation. They
are not signed, so Windows warns before the first start. Put them into a folder of your own user account,
because the configuration contains passwords. For the server the Windows firewall must let its
ports through.

**Status:** new. Tested automatically and with sound in Wine, not yet with real sound cards, serial
ports and CM108 chips on Windows.

Everything works as on Linux, except:

- Sound devices are called `MME:…`; `frn-client audio` lists them. `MME:default` is the one chosen
  in Windows.
- Serial ports: `PTT=COM:COM3:RTS:N`. The client uses a port alone; PTT and COS may share it.
- CM108: `PTT=CM108:1:GPIO3:N` takes the first chip. `frn-client radio` lists all; instead of the
  number a part of the name works, such as `VID_0D8C&PID_000C`. The wires `ST`, `SR`, `LE` and
  `GPIO` do not exist.
- Paths may contain `\` or `/`. A name without a folder in `PidFile` is a file in the current folder.
- There are no signals: `ReopenLogSignal` has no meaning, `stop`, `reload` and `reopenlog` work.
  Ctrl+C and closing the window end the programs properly.
- `daemon` runs without a window until you log off. To start it with the computer, make a task in the
  Task Scheduler with *Run whether user is logged on or not* and `frn-client.exe run` or
  `frn-server.exe run server.ini`.
- Scripts are `.exe`, `.bat` or `.cmd` files. Batch files get `_` in place of `" % ! ^ & | < >`
  and control characters, because names and messages of others could start programs with them.

## Web interface

On by default, for this machine only: the server at `http://127.0.0.1:8024/`, the client at
`http://127.0.0.1:8022/`. The first password is in `web-password.txt` in the data directory;
the log names the file. Set your own under *Password and API*.

It shows and moderates what is going on, and changes the settings and rooms of the running
program. Changes are checked, applied and written to the original configuration files, whose
comments stay. English, Italian, German and French follow the browser's language and can be
chosen by hand.

In `server.ini` or `frnconsole.cfg.unix`:

```ini
[Web]
WebEnabled=Yes
WebListen=127.0.0.1:8024
WebHosts=radio.example.org
WebPath=/frn
WebTrustedProxies=127.0.0.1
WebHttps=No
WebAllowUnsafeSettings=No
```

| key | meaning |
|---|---|
| `WebEnabled` | `No` switches the pages off |
| `WebListen` | addresses and ports, separated by blanks |
| `WebHosts` | host names under which the pages may be opened; IP addresses and `localhost` always work |
| `WebPath` | folder under which a reverse proxy publishes the pages |
| `WebTrustedProxies` | IP addresses of proxies whose `X-Forwarded-For` and `X-Forwarded-Proto` are believed |
| `WebHttps` | `Yes` if the outside is always HTTPS, for proxies that do not send `X-Forwarded-Proto` |
| `WebAllowUnsafeSettings` | `Yes` lets the pages change settings that name programs, files or the command channel. Whoever has the password can then run programs on this machine |
| `WebSetup` | `Yes` while the setup is not finished; written by the program |
| `WebPasswordHash` | written by the program. Password forgotten: delete this line, then `reload`; a new first password is made |

These keys can only be changed in the file.

### Talking with the browser

The page of the client has a panel to take part without a radio. *Listen here* plays what the room and
the radio say. *Microphone* shows a button that works like the one of a radio: hold it with the mouse,
a finger or the space bar, and talk. The room hears you as this station; so does the radio, if a PTT
wire is set up and *Use the transmitter* is on. Whoever talks first goes first.

Browsers give the microphone only to pages with HTTPS or on the computer itself. From another
device, use a reverse proxy with HTTPS, or SSH as under [First start](#first-start). Listening works
without that. Up to 8 browsers can be connected at a time.

### Reverse proxy

The password travels unencrypted without HTTPS, so put a proxy in front before opening the
pages to the network. Set `WebHosts` to the public name and `WebTrustedProxies` to the address
of the proxy. For a folder also set `WebPath`; the proxy may keep or remove the folder.

nginx:

```nginx
location /frn/ {
    proxy_pass http://127.0.0.1:8024;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
    # For talking and listening with the browser
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
}
```

Caddy (sets the headers by itself):

```caddy
radio.example.org {
    reverse_proxy /frn/* 127.0.0.1:8024
}
```

Apache (with `mod_proxy_http`, `mod_headers` and, for the voice, version 2.4.47 or later):

```apache
ProxyPreserveHost On
ProxyPass        /frn/ http://127.0.0.1:8024/frn/ upgrade=websocket
ProxyPassReverse /frn/ http://127.0.0.1:8024/frn/
RequestHeader set X-Forwarded-Proto expr=%{REQUEST_SCHEME}
```

## REST API

Off by default. Switch it on under *Password and API*, or in the file:

```ini
[Api]
ApiEnabled=Yes
ApiPublicScopes=status
```

It uses the addresses of the web interface and also works with `WebEnabled=No`.
`GET /api/v1` lists all requests. Tokens are made on the page, shown once and stored as a hash:

```sh
curl -H "Authorization: Bearer $TOKEN" http://127.0.0.1:8024/api/v1/clients
```

| scope | allows | can be public |
|---|---|---|
| `status` | uptime, visible rooms, connection | yes |
| `clients` | who is there, without e-mail and IP address | yes |
| `chat` | read and send messages | no |
| `moderate` | mute, block, move, admins, access list, notice; shows client IDs and what else the program knows, on the server also e-mail and IP addresses | no |
| `control` | connections, transmitter, log (can contain e-mail and IP addresses), reload | no |
| `settings` | read and change settings and rooms | no |

Whoever may change settings can also enter another server, manager or proxy, which then receives the
stored password for it. Give the scope `settings` only to somebody you would tell these passwords.

Public scopes need no token, and other web sites may read them, for example for a status page.
Too many requests from one address get the answer 429.

## Firmware for the KV4P HT

`firmware/` puts an FRN client onto the [KV4P HT](https://kv4p.com) itself (ESP32 with SA818
radio module): the radio joins a room over Wi-Fi, without a computer. **One program runs on all
board versions, v1.x to v2.1, with a VHF or UHF module.** It reads the factory's description of
the board, or else feels which wires are connected, and asks the module which band it can do.
Both can also be chosen by hand.

It does: rooms, backup server, voice both ways, CTCSS, time limits, room change with DTMF, tones
at the end of a transmission, station identification in Morse code, web page in four languages,
updates over Wi-Fi.

**Status:** experimental. Start, detection of the board, Wi-Fi, web page and connection to a server
work on a real v1.5 board. Everything that needs the radio module has only been tested in
Espressif's emulator, with a simulated VHF and UHF module. See the list below.

### Installing

Connect the board by USB. The simplest way is the
[web flasher](https://lupettohf.github.io/rustfrn/). Or unpack `frn-kv4p-….tar.gz` from a release and use
[esptool](https://github.com/espressif/esptool):

```
esptool --chip esp32 erase-region 0xe000 0x2000
esptool --chip esp32 write-flash 0x1000 bootloader.bin 0x8000 partitions.bin 0x10000 frn-kv4p.bin
```

`frn-kv4p-…-update.bin` is for updates on the board's own page. From the source:
`./build.sh flash` in `firmware/`.

Do not erase the whole flash memory: the factory's description of the board is in it. The
original firmware can be installed again at any time.

### Setup

1. Connect to the Wi-Fi network `FRN-Setup-…` and open `http://192.168.71.1`.
2. Choose a password for the page. Enter Wi-Fi, FRN account and frequency; save and restart.
   The setup network is not encrypted, so do this where nobody listens.
3. The page is then at `http://frn-radio.local` or at the address your router shows.

Hold the BOOT button for five seconds to delete the page's password and return to the setup
network. All other settings stay. The board sends only while a frequency inside the band of its
module is set; you need the licence for that frequency.

| Light | Meaning |
|---|---|
| blue | no connection to the server |
| dim green | ready |
| green | receives |
| red | transmits |
| amber | something is wrong, the page says what |

The page has no encryption and updates carry no signature: use the board only in a network you
trust, and do not make its page reachable from the internet.

### To check on a real board

Use a dummy load and full charge for the first tests.

- [ ] The page shows the right board version and band.
- [ ] After power on, during a restart and during an update the transmitter stays off.
  A restart from the page in the middle of a transmission ends it at once.
- [ ] "Send a test tone" is heard clean on a second radio; it stops by itself.
- [ ] A voice from the radio is heard at normal speed and pitch in the room, and the other way round.
- [ ] The levels fit (*Level from the radio*, *Level to the radio*).
- [ ] The receiver opens and closes with the squelch, also with CTCSS.
- [ ] A long transmission ends at the limit. After that nothing is sent until the server has been
  quiet for 10 seconds.
- [ ] It is still connected after a day, and after the router was switched off and on.

### Building and testing

ESP-IDF is downloaded by the first build; the Rust toolchain comes from
[espup](https://github.com/esp-rs/espup). `emulator.sh` builds the variant for the emulator, and
`cargo run -p frn-board --example sim 8030 settings.txt` runs page and logic on a PC.
Another board needs an entry in `crates/frn-board/src/board.rs`.

## Releases

`.github/workflows/build.yml` tests and builds everything on each change, with the scripts in
`ci/`; they also run in any Ubuntu 22.04, and `ci/windows.sh` on Windows. For a release, set the same version in `Cargo.toml` and
`firmware/Cargo.toml`, build once so that both `Cargo.lock` follow, commit, and push a tag:

```
git tag v0.1.0
git push origin v0.1.0
```

The programs, the firmware and their checksums are then published, and `flasher.yml` puts the new
firmware into the web flasher. For that, GitHub Pages has to be switched on once: *Settings*,
*Pages*, *Source: GitHub Actions*.

## Safety

New keys, all optional:

| program | key | default | meaning |
|---|---|---|---|
| server | `[Server] ServerOwnerPassword` | none | without a system manager, anybody who gives the owner's e-mail address is the owner. This password prevents that |
| server | `[Server] RolesNeedConfirmation` | see right | owners and admins get their rights only if a system manager has confirmed their password. Not set: yes in rooms that use a manager |
| client | `[Radio] PttMaxTime` | 600 | seconds after which the transmitter is switched off; it stays off until the server has been quiet for 10 seconds |

- The client switches the transmitter off whenever it ends, except when it is killed with
  `SIGKILL`. Under systemd, `ExecStopPost=/path/to/frn-client down /path/to/frnconsole.cfg.unix`
  covers that case too.
- The command channel (`CommandEnabled`) has no password. Every user of the machine can use it.
- The connection to servers and system managers is not encrypted, passwords included; that is
  how the FRN protocol works.
- Scripts get data that others have chosen, such as callsigns, as arguments. They have to quote
  them, and must not take an argument that begins with `-` for an option.

## Licence

[GPL-3.0](LICENSE). The configuration files of the originals are not included; they belong to the
author of [AlterFRN](https://alterfrn.ucoz.ru).
