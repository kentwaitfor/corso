# Corso

A Rust port of [Paseo](https://github.com/getpaseo/paseo), drawn with [GPUI](https://www.gpui.rs): the daemon that runs
AI coding agents, and one client for desktop, iOS and the web.

**Unofficial.** This project is not affiliated with or endorsed by Paseo or its authors. Please don't report its
problems to them.

## State

Early. There is nothing to install or use yet. So far the repository holds:

| Folder | What it is |
| --- | --- |
| `crates/corso-core` | The rules for agents, timelines, projects and workspaces, without any provider or storage |
| `crates/corso-daemon` | The program of the daemon and its commands. It puts the parts below together |
| `crates/corso-system` | What the daemon needs from the machine: files, processes, sockets, HTTP and time |
| `crates/corso-events` | What the parts of the daemon tell each other |
| `crates/corso-storage` | What the daemon keeps on disk, in the files and tables that Paseo uses |
| `crates/corso-config` | The daemon's settings and password, where it listens, and its log |
| `crates/corso-terminal-host` | The process that keeps terminals while the daemon restarts, and what the daemon knows of them |
| `crates/corso-workspaces` | Projects and workspaces, their setup, scripts and icons |
| `crates/corso-agents` | Running agents, their schedules, and the tools that agents get |
| `crates/corso-server` | Connections, and what clients ask for on them |
| `crates/corso-git` | Git, and what happens in folders |
| `crates/corso-code-hosts` | GitHub, GitLab and Gitea, and the pull requests that agents watch |
| `crates/corso-tunnels` | Tunnels that make a local port reachable from the internet: Cloudflare's, Tailscale's, and the port for others. Also the network tunnel, through which the desktop app's browser reaches what the daemon's computer reaches |
| `crates/corso-providers` | The port for AI providers, and what the adapters behind it share |
| `crates/corso-mock-provider` | The provider for tests, which answers without an AI service |
| `crates/corso-claude`, `crates/corso-codex`, `crates/corso-opencode`, `crates/corso-acp` | An adapter for each AI provider. Antigravity is in `corso-acp` |
| `crates/corso-highlight` | Which part of code is what, and its colors, for the daemon and the clients. Languages are still being added |
| `crates/corso-protocol` | The messages between Paseo's clients and daemon, as Rust types |
| `clients/corso-client` | The rules for a client's connection to a daemon, without any network or interface |
| `clients/corso-content` | What the clients show and copy of markdown, and which links are in it, without drawing it |
| `clients/corso-hosts` | What a person types to reach a daemon, and the daemons that the app knows, without any interface |
| `clients/corso-hosts-view` | The form for a direct connection to a daemon |
| `clients/corso-network` | The same connection over real WebSockets, on Mac, Linux, iOS and in the browser |
| `clients/corso-own-daemon` | Starts the desktop app's own daemon, and knows which one the app may stop. The app does not use it yet |
| `clients/corso-second-start` | What happens when the desktop app is started while it runs. The app does not use it yet |
| `clients/corso-settings` | What a person chose for the app, as Paseo keeps it, without any interface |
| `clients/corso-settings-view` | The settings, drawn. Only the choice of a theme works yet |
| `clients/corso-ui` | The interface, drawn with GPUI: themes, names for elements, screens, chat text, and a driver for its tests |
| `clients/corso-app` | The app for Mac, Linux, iOS and the browser |
| `clients/corso-terminal` | What a terminal of the clients does: keys, mouse reports, its size, following the daemon, and what to draw where |
| `clients/corso-terminal-view` | Draws a terminal with GPUI |
| `clients/corso-browser` | Which web pages are open, their addresses, and what the browser pane does with them, without any interface |
| `clients/corso-browser-view` | The browser pane, drawn |
| `clients/corso-browser-program` | Starts the program that runs Chromium, and talks to it |
| `clients/corso-browser-link` | What the app and the program that runs Chromium say to each other |
| `browser` | [The program that runs Chromium](browser/README.md) for the browser pane on Mac and Linux. So far only the Linux app uses it |
| `tools/protocol-gen` | Generates those types from Paseo's published package, and compares the two |
| `parity` | Recorded sessions of the original Paseo 0.22.4 daemon, and the tool that compares another daemon with them |
| `docs` | The [plan](docs/port-plan.md), [test design](docs/test-design.md), [scope](docs/scope/README.md), [process contract](docs/process-contract.md), [trial findings](docs/findings.md), [map of Paseo's code](docs/upstream/README.md), [names](docs/names.md) and [checks](docs/checks.md) |

The port matches Paseo 0.22.4 and speaks its protocol, so that either half can be tested against the original.
The targets are macOS on Apple silicon, Linux on arm64 and x86-64, iOS, and the web.

## Versions

There is no release yet. [Versions](docs/releases.md) mirror the Paseo version that the port matches, with a suffix
for the port's own progress, starting at 0.22.4-alpha.1. [CHANGELOG.md](CHANGELOG.md) says what each one brings.

## Build and test

You need Rust 1.100 or later, Node 22.18 or later, and git.

```sh
cargo test                     # the message types, against the recordings
node scripts/check.mjs all     # every check
```

To run Claude agents from the source, install the daemon's helper first, which runs Anthropic's Agent SDK:

```sh
npm ci --prefix crates/corso-claude/claude-helper
```

The Node program that compiles and runs plugins has an installer of its own:

```sh
node crates/corso-plugins/plugin-host/install.mjs
```

Then build the daemon and start it in the background. It keeps its data in `~/.corso`, or in
the folder in `CORSO_HOME`, and listens on `127.0.0.1:6869`:

```sh
cargo build --release -p corso-daemon
target/release/corso-daemon start     # also: status, restart, stop
```

No check calls a paid model or touches your own `~/.paseo`.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) first. Every change starts with an issue that the maintainer has accepted.
Report security problems as described in [SECURITY.md](SECURITY.md).

## License

[Apache-2.0](LICENSE). Parts are derived from Paseo, which has the same license. See
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
