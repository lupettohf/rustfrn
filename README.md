# FRN server and client in Rust

Rewrites of the AlterFRN console server (r7348) and console client (r7920) for the
Free Radio Network. Both read the original configuration files, use the original data
files and accept the original command lines.

| program | configuration | start |
|---|---|---|
| `frn-server` | `server.ini`, `networks.cfg`, `intflags.cfg` | `frn-server run server.ini` |
| `frn-client` | `frnconsole.cfg.unix` | `frn-client run frnconsole.cfg.unix` |

Build: `cargo build --release` (the client needs the ALSA development files). The programs
are written to `target/release/`.

`debug` prints the log to the terminal, `run` writes it to the log file, `daemon` goes to the
background. `help` lists all commands. Both programs also have `reload`: it reads the
configuration files again and applies them without a restart; if anything in them is invalid,
nothing changes.

`TODO.md` holds the project plan.
