# TODO

Commit only at milestones; run the control check (build, tests, comparison with the originals) after each one.

## 1. Server rewrite
- [x] Shared code: client IDs, GSM codec, charsets, INI editing, WAV, command-channel encoding
- [x] server.ini, networks.cfg, intflags.cfg, .dat files, command line
- [x] Live server: clients, rooms, voice relay, parrot, moderation, command channel
- [x] System manager link
- [x] Side-by-side comparison with the original server
- [x] **Milestone commit + control check**

## 2. Client rewrite
- [x] frnconsole.cfg, command line, command channel, amplitude port
- [x] Protocol, reconnect, backup servers, proxies, system manager (register, dynamic password)
- [x] Audio, radio interfaces, DTMF, sounds, hours, informer, recorder
- [x] Comparison with the original client
- [x] **Milestone commit + control check**

## 3. Security audit
- [x] Audit both programs, malformed-input tests, fixes
- [x] **Milestone commit + control check**

## 4. Web UI (server and client)
- [x] Status, client lists, moderation, messages, logs
- [x] Optional: on/off switch in each config file, **on by default** (safe default: this machine
      only, login required, until configured otherwise)
- [x] Send screenshots to the user for vetting as screens are finished
- [x] **Reconfigure on the fly, for both server and client**: change settings from the web UI and
      apply them to the running program without a restart, and save them to the original config
      files (comments kept)
  - [x] Core supports live reload of its configuration (build this in from the start, not in the UI)
  - [x] Server: server.ini, rooms and room options (add/edit/remove), internal flags, managers
  - [x] Client: account, server/room, audio, radio, sounds, hours, informer, recorder
  - [x] Validate everything before applying; keep the old settings if anything is invalid
  - [x] Show which settings, if any, briefly interrupt service (e.g. ports, audio device)
  - [x] Settings that name scripts or file paths are not editable from the web UI unless
        explicitly enabled in the config file, because they can run programs on the machine
  - [x] Passwords are write-only: never sent back to the browser
- [x] **Works behind a reverse proxy** (web UI and REST API): sub-path or own host name, HTTPS at the
      proxy, real client address from trusted proxies only; examples for nginx, Caddy and Apache
- [x] Languages: English, Italian, German, French; chosen by the browser, changeable
- [x] No redundant texts; checked for contrast, sizes, placement and all usual aspect ratios
- [x] **REST API, server and client**: optional, on/off switch in each config file
  - [x] Access tokens with scopes (status, clients, chat, moderate, control, settings), revocable
  - [x] Public scopes that need no token, for example for a status page; none unless configured
  - [x] Request limits; the list of endpoints is part of the API
- [x] **Milestone commit + control check**

## 5. Overall recheck of every stage
- [x] Server: every command, config key, protocol message and data file of the original
- [x] Client: the same
- [x] First audit: all attack scripts again, against the final code
- [x] Web UI and REST API: live functions, languages, layout, proxies

## 6. Client firmware for custom platforms, first the KV4P HT (ESP32 + SA818)
The FRN client runs on the board itself, without a computer (decided 2026-12-27). Reference for
features and wiring: https://github.com/JigenDaisuke/KV4P-FRN-Gateway (GPL-3.0: no code copied).
- [x] Toolchain in a local folder; shares protocol, voice codec and web design with frn-client
- [x] Board layer with all pins and parts in one place, so that other boards can be added
- [x] **One build for all KV4P HT board versions and for VHF and UHF modules**: detected where the
      hardware allows it, otherwise chosen in the settings; nothing decided at compile time
- [x] Wi-Fi with setup access point, login, rooms, backup server, voice both ways, squelch, PTT limits
- [x] DTMF room change, courtesy tones, station identification
- [x] Web page: status and settings, four languages, password; update over Wi-Fi
- [x] Tests of everything that does not need the board; hardware checks listed in the README
- [ ] **Milestone commit + control check**

## 7. Second security check
- [ ] Re-audit with the web UI and REST API: tokens and scopes, proxy headers, login, sessions, CSRF, injection, access from the network
- [ ] **Final commit + control check**

### Found by the second security audit
- [x] CM108/COM wires from the web only on real hidraw and serial devices, checked again when opened
- [x] Transmitter off when the sound card stalls while playing out (drain blocks, core has no own limit)
- [x] intflags.cfg: deleted room or bad flags make the file unreadable
- [x] Web connections limited per address
- [x] Lock between processes for the ini file
- [x] Minor: warning for undeclared proxy and fading lockout; stored passwords and changed hosts; log and scope control; owner and mode of web-password.txt

### Found by the second comparison of the server (details: scratchpad re-srv)
- [x] A1 base folder is that of the program (like the original), then the current one
- [x] A2 DataDir only for the *.dat files
- [x] A3 A4 intflags reread disconnects as the original; NOLIST ignored for DIFF/UTF8 clients
- [x] A5 A6 A7 mute/block rules: keep an existing mute, replace offline, ExactMuteBlock
- [x] A8 author name in both charsets (field 9 and tag A)
- [x] A9 A10 refused login: notice and SEF
- [x] A11 room without active manager falls back to STANDALONE
- [x] A12 movetemp 0
- [x] B flood limit, BANDWIDTH time, OutputBufferFactor=0, rights list on mode change, no CD at stop, setloglevel values, pid file text
- [x] C CommandLogLevel, LogAdmin like the original, start-up lines, extension flags, handshake details, NetFrom

### Found by the second comparison of the client (details: scratchpad re-cli*)
- [x] 1 RX ends at the server's marker, not after 0.6 s; long safety timeout only
- [x] 2 RxAlign drops late sound as the original
- [x] 3 band replaced for PC and crosslink clients; ClientType by prefix
- [x] 4 forced backup without address or port stops with an error
- [x] 5 16 manager answers NU, NOK, "-"
- [x] 6 [System].CharsetName for log and console
- [x] 7 mutetemp 0, movetemp 0
- [x] 8 LogRxLong; 9 option values by prefix; 17 factor 0; 18 LoopProtectionTime as time; 19 ProxyCharsetName
- [x] 10 reopen a sound card that hangs
- [x] 11 12 13 LogTiming counters, diagnostic switches, command log
- [x] 14 15 buffers, checkinput
- [x] 20 second dynamic password
- [x] settings without effect in the original too: not shown in the web interface (LogKeepalive)
