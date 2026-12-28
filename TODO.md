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
- [x] **Milestone commit + control check**

## 7. Second security check
- [x] Re-audit with the web UI and REST API: tokens and scopes, proxy headers, login, sessions, CSRF, injection, access from the network
- [x] Audit of the firmware: transmitter safety, memory, hostile servers, page
- [x] **Final commit + control check**

## 8. Recheck against the original goals
- [x] Every feature and setting of the original client and server is there, or named as missing
- [x] Bugs, missing pieces, leftovers
- [x] **Commit + control check**

## 9. Windows (decided 2026-12-28: client first, then server)
- [x] Shared parts: files and access rights, PID file, background, character sets
- [x] Client: sound, serial ports, CM108, scripts, command line, web page
- [x] Client tested in Wine: connection, all commands, voice both ways, PTT
- [x] Security check of the new code for Windows
- [x] Client built and tested by GitHub on Windows
- [x] **Milestone commit + control check: client**
- [x] Server: the same; tested in Wine with a Linux and a Windows client
- [ ] `.zip` in the releases
- [ ] **Milestone commit + control check: server**

## 10. Easier start (decided 2026-12-28)
- [x] Sound cards, serial ports and CM108 chips are found and offered as lists on the web page
- [x] `setup` command and assistant on the web page for client and server
- [x] Every choice on the settings pages is checked against what the programs understand
- [x] Tests: from an empty folder to a connected client, languages, phone, Windows
- [x] Security check of the new code
- [x] **Milestone commit + control check**
