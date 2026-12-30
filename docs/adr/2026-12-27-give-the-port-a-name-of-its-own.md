# Give the port a name of its own

Status: accepted

## The question

The port was called "Paseo RS", `paseo-rs` or `paseo-rust-gpui`, depending on the place. People could take it for Paseo,
which it is not. In the long term it may also become more of a fork than a port. But parity comes first, and until then
it has to work with Paseo's apps, commands, plugins and skills, which look for many things by name. Which names change,
and when?

## The decision

The port is called Corso. What is only ours gets that name now, and what both share keeps Paseo's. Some of the shared
names may change after parity, each in a change of its own. [The list](../names.md) says which, why and when.

- **The data folder** is `~/.corso`. `CORSO_HOME` names another one and wins over `PASEO_HOME`, which keeps working.
  Paseo has no such second variable, so this is a small, lasting difference.
- **What the daemon starts** gets the folder as `PASEO_HOME` only, so that Paseo's command finds the right daemon.
- **An existing `~/.paseo-rs`** is used where it is if there is no `~/.corso`.
- **`paseo.json`** stays. After parity, Corso may prefer a `corso.json` and read `paseo.json` otherwise.
- **The README** calls Corso a Rust port of Paseo and credits it.

## Other options

- **Rename everything at once.** It would be the clearest for people. But Paseo's command and app would no longer find or
  understand the daemon, scripts in people's projects would break, and most comparisons with Paseo would fail.
- **Rename only the app.** It is the least work. But the daemon, its folder and its processes would still look like
  Paseo's to somebody who has both.
- **Move `~/.paseo-rs` to the new place.** There would be one folder name for everybody. But chats, worktrees and Git
  save full paths, and all of these would have to be changed without a mistake.

## What this costs and brings

- Nobody has to guess whether a program, a folder or a process is Paseo's or ours, and both can be on one machine.
- A `PASEO_HOME` that was set for Paseo no longer decides about Corso once `CORSO_HOME` is set.
- Two names have to be explained as long as there are both. The daemon still says "Paseo" in its own texts until parity.
- Comparisons of the app's texts and pictures have to replace the name before they compare. Everything else in them stays
  as strict as before.

## How to check it

- Tests of the daemon and the app check the order of the variables and of the folders.
- `own-commands.e2e.test.ts` starts a daemon with both variables, and checks its folder and what it passes on.
- A reviewer asks for each new name whether something of Paseo's looks for it, and adds it to the list.
