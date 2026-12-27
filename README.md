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
| `WebPasswordHash` | written by the program. Password forgotten: delete this line, then `reload`; a new first password is made |

These keys can only be changed in the file.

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
}
```

Caddy (sets the headers by itself):

```caddy
radio.example.org {
    reverse_proxy /frn/* 127.0.0.1:8024
}
```

Apache (with `mod_proxy_http` and `mod_headers`):

```apache
ProxyPreserveHost On
ProxyPass        /frn/ http://127.0.0.1:8024/frn/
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
| `moderate` | mute, block, admins, notice; shows e-mail and IP addresses | no |
| `control` | connections, transmitter, log (can contain e-mail and IP addresses), reload | no |
| `settings` | read and change settings and rooms | no |

Whoever may change settings can also enter another server, manager or proxy, which then receives the
stored password for it. Give the scope `settings` only to somebody you would tell these passwords.

Public scopes need no token, and other web sites may read them, for example for a status page.
Too many requests from one address get the answer 429.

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

`TODO.md` holds the project plan.
