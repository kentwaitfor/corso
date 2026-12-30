# Split the daemon into crates that depend one way

Status: accepted

## The question

The daemon is one program, and nearly all of it is one crate, `corso-daemon`, with about 155,000 lines. Its rules are in
`corso-core`. Everything else is together: the providers, Git, storage, terminals, code hosts and connections.

- After any change, all 1,046 of its Rust tests are built into one program and run together.
- Nothing stops one part from using any other. By now 27 parts, about 80,000 lines, depend on each other in a circle.

[The plan](../port-plan.md) has only a guess for the crates, "to settle in Phase 1". Later phases will add to the
daemon, so the question is where its boundaries are, and what holds them.

## The decision

The daemon stays one program. Its code moves into 16 libraries, and `corso-daemon` keeps only what starts the program
and puts the parts together. Of these libraries, each may use only the ones that its line names. The table leaves out
`corso-core`, `corso-protocol` and the other libraries that exist already.

| Crate | What it holds | What it may use |
| --- | --- | --- |
| `corso-system` | Files, processes, programs, HTTP, sockets, time | none |
| `corso-events` | What the parts of the daemon tell each other | none |
| `corso-providers` | The port for AI providers, and what their adapters share | system |
| `corso-storage` | The database and other stored files | system |
| `corso-git` | Git, and watching folders | system |
| `corso-config` | Settings, passwords, the log | providers, system |
| `corso-claude`, `corso-codex`, `corso-opencode`, `corso-acp` | One adapter each. Antigravity is in `corso-acp` | providers, system |
| `corso-mock-provider` | The provider for tests | providers |
| `corso-code-hosts` | GitHub, GitLab, Gitea, and watched pull requests | git, system |
| `corso-terminal-host` | The process that keeps terminals | config, events, system |
| `corso-workspaces` | Workspaces, their setup and scripts | terminal-host, git, storage, events, system |
| `corso-agents` | Running agents, schedules, the agents' tools | code-hosts, providers, storage, events, system |
| `corso-server` | Connections and what clients ask for | all of the above except the providers' adapters |

Three rules hold for crates that come later, too:

- **No provider's crate uses another one.** What two of them need goes to `corso-providers`.
- **Only the program knows which providers there are.** `corso-server` and `corso-agents` see the port.
- **A crate is not a reason for a port.** Storage and Git have one implementation each, so they get none.

## Other options

- **Leave it as one crate.** There is nothing to move, any part can use any other without making something public, and
  the compiler reports every unused function. All tests together also run fastest this way: 34 seconds, against 57
  in the trial. But the circle would keep growing.
- **Split off only the providers and Git.** It is about half of the work, and it helps where a crate is easiest to
  test alone. But agents, workspaces and connections would stay in one crate, with the circle among them.
- **One crate for each domain and each adapter.** The boundaries would be tighter. Nobody tried this. Our guess is that
  many of these crates would be small and change together with a neighbor.
- **Several programs.** A fault in one would not stop the others. But Paseo's daemon is one program beside its terminal
  process, and messages between programs would be new behavior.

## What this costs and brings

All numbers come from a trial on one Mac with 14 cores. In it the whole daemon was compiled as these crates, and all its
Rust tests passed.

- **A change is tested where it happens.** The Codex adapter's 86 tests are built and run in about a second. In the one
  crate, building takes 7 seconds and running everything 34.
- Our own code builds from empty in 29 seconds instead of 44.
- **All tests together take longer**, because Cargo runs the crates' tests one after another. Git's tests are more than
  half of that, since they wait for Paseo's limit of 64 Git commands per second. In tests only, the limit may be higher.
- A change in `corso-core` or `corso-protocol` still needs nearly all tests. That was so for 131 of the 315 daemon
  changes before this record.
- **The compiler no longer reports an unused function that is public in a library.** Reviewers have to look for them.
- Rust lets a crate add a trait to a type only if one of the two is its own. A few places need a small type in between.
- `corso-server` stays large, with about 36,500 lines of request handling. This record leaves open how to divide it.
- Paseo's own tests of the daemon do not get faster.

## How to check it

- Cargo refuses crates that depend on each other in a circle.
- The `Cargo.toml` of each crate lists only what the table allows. No provider's crate has another one in it, and
  neither `corso-agents` nor `corso-server` has one outside its `dev-dependencies`.
- `node scripts/check.mjs` tests a changed crate and those that use it. After a change in `corso-codex` it does not run
  Git's tests.
- `corso-daemon` holds no request handling and no adapter.
