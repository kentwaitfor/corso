# Build in what the daemon needs, and run plugins outside it

Status: accepted

## The question

Paseo's daemon is a Node program. It runs 21 built-in plugins inside itself and starts a Node process for each plugin that
a user installs. The port's daemon is in Rust, so it cannot run TypeScript inside itself.

[The plan](../port-plan.md) puts all server plugins, built-in ones too, in a Node host. But two of Paseo's built-in plugins,
the one for `.worktreeinclude` files and Antigravity, are in Rust already, and the next two, for tunnels, are small. Features
that Paseo does not have will come later, too. So the question is where each of these runs, and how the daemon talks to code
that is not its own.

## The decision

A feature takes one of three forms. The rest of the daemon sees only a port and does not know which form is behind it.

| Form | Where it runs | When it comes |
| --- | --- | --- |
| Built in | In the daemon, in Rust | Now |
| TypeScript plugin | In a Node process of its own | Phase 3.5 |
| Rust plugin | In a process of its own | With the first one, after parity |

**These questions choose the form.** The first yes decides:

1. Must it run in Paseo too, or does it need a screen in Paseo's apps? It is a TypeScript plugin.
2. Does the daemon need it for its own work, or does Paseo ship it as a part that always runs? It is built in.
3. Is it at the edge of the core, or still being tried out? It is a Rust plugin, and may be built in later.

For Paseo's own built-in plugins this means:

- **Built in:** the Cloudflare and Tailscale tunnels, in Phase 3.5. `.worktreeinclude` and Antigravity stay as they are. To
  clients they look as in Paseo: not in the list of plugins, always on, with the same names, logs and settings.
- **Decided one by one in Phase 7**, after a check of the vendor's terms: the other agents and usage meters. A large one may
  run as Paseo's TypeScript, although question 2 says otherwise.
- **Left out:** the meters for Claude and Codex, as the plan says.

**TypeScript plugins run on Paseo's own code.** A small Node program of ours loads the parts of Paseo that compile a plugin,
run it and give it its API. We ship them unchanged. Installing, starting and watching plugins, their settings and logs, and
everything that a plugin asks of the daemon are in Rust.

**The daemon and a plugin talk over a private pipe.** It carries Paseo's own messages for plugins, as JSON and raw bytes, each
with its length in front. Only the start message of the Node program may hold something that only Node understands. So a
plugin in another language can use the same pipe.

**Plugins that users install are trusted code, as in Paseo.** They are off until the user turns plugins on. After that they
have no sandbox and may do all that the user can do.

There are two new crates, besides those in
[the record about crates](2026-12-27-split-the-daemon-into-crates.md):

| Crate | What it holds | What it may use |
| --- | --- | --- |
| `corso-tunnels` | The port for tunnels, the open tunnels, and the two built-in adapters | events, system |
| `corso-plugins` | The pipe, the Node program, and all that manages plugins | agents, workspaces, tunnels, providers, git, config, storage, events, system |

`corso-server` may use both. `corso-agents` and `corso-workspaces` know nothing of plugins. They have ports for the moments at
which Paseo asks plugins.

Not decided here: installing Rust plugins that others wrote. Paseo has nothing like it, so it waits until after parity.

## Other options

- **All built-in plugins in the Node host, unchanged**, as the plan said. We would get Paseo's changes to them for free. But
  even somebody without any plugin would have a Node process running for tunnels, and Paseo itself has them in its daemon.
- **Built-in plugins as Rust programs of their own.** A fault in one would not stop the daemon, and the pipe would be tested
  early. But the tunnels belong to the daemon's own work, and each would add a process that Paseo does not have.
- **Our own Rust or TypeScript code in place of Paseo's plugin code.** We would depend on fewer packages. But this is the
  side that plugins touch, so every difference could break one. Plugins need Node either way.
- **A sandbox for installed plugins.** It would protect the user better. But plugins are written for full access, and Paseo
  gives it to them. Limits can be proposed after parity.
- **Node's own format for the pipe.** It would save our start file some work. But only Node can read it.

## What this costs and brings

- Tunnels work without Node, and before anything for plugins is built.
- One plugin serves Paseo and the port, without changes.
- **We follow Paseo's changes to the tunnels by hand.** The two are 632 lines in Paseo 0.22.4, without tests.
- **Each new version of Paseo may change its plugin code.** Then the packages are updated, and our start file has to fit
  again. It uses parts of Paseo's server that are not meant for others.
- **The package gets larger.** It gains Paseo's client, plugin and protocol packages, parts of its server, esbuild, TypeScript,
  zod and what these need. Paseo's own packages are Apache-2.0. The licenses of the others and the added size are not
  checked yet. Both have to be done before the first of them ships.
- **JSON holds fewer kinds of values than Paseo's format.** We found no plugin that needs more, but we have not searched for
  one.
- **An installed plugin can do harm**, as in Paseo. The user has to trust whoever wrote it.
- A Rust plugin will cost a process. As a first hint, the daemon's own program started and ended in 0.03 seconds with 12 MB
  of memory on one Mac.
- Moving a Rust plugin into the daemon is a small step for tunnels. For agents it is not, because Paseo's messages for them
  differ from our port for providers.

All of this comes from reading Paseo 0.22.4. The pipe has not been tried.

## How to check it

- Paseo's test of its two built-in tunnel plugins passes on the port while no Node process runs for plugins.
- Paseo's tests of plugins pass, and the check `plugin-host` runs its example plugins and a sample from the registry,
  unchanged, on both daemons.
- A test plugin that is not a Node program answers over the pipe.
- The `Cargo.toml` of each crate lists only what the table allows. Neither `corso-agents` nor `corso-workspaces` names
  `corso-plugins`.
- The packages from Paseo are pinned to one version, and the repository holds no changed copy of them.
