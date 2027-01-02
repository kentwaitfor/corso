# Versions and releases

The port's version mirrors the Paseo version it matches, with a suffix for the port's own progress. The first one is
**0.22.4-alpha.1**: the first try at matching Paseo 0.22.4. All crates share one version, set in the main `Cargo.toml`.

## How a version is made

| Part | Meaning | When it changes |
| --- | --- | --- |
| `0.22.4` | The Paseo version that the port matches | Only when the port moves to another Paseo version |
| `alpha`, `beta`, `rc` | How far the port is | `alpha` until the daemon is ready for daily use, which is the goal of Phase 3 of [the plan](port-plan.md). `beta` until the clients are ready too. `rc` for a last trial |
| `.1` | The port's own count | With every release. It starts at 1 again when a part before it changes |

- The port never raises a number of `0.22.4` for its own changes, because Paseo may use that version itself. A fix in
  the port is the next `alpha`, and moving to Paseo 0.22.5 would give `0.22.5-alpha.1`.
- A plain `0.22.4` would say that the port matches Paseo 0.22.4 in full. Until the maintainer decides that, every
  version has a suffix.
- The numbers sort in this order in [Semantic Versioning](https://semver.org/#spec-item-11) and in Cargo:
  `0.22.4-alpha.1`, `0.22.4-alpha.2`, `0.22.4-alpha.10`, `0.22.4-beta.1`, `0.22.4-rc.1`, `0.22.4`, `0.22.5-alpha.1`.
- The version doesn't show whether an update breaks something. The changelog says so, under "Breaking".

Write the project's name with the version, as in "Corso 0.22.4-alpha.1", so that nobody takes it for Paseo's.

## Pull requests

They change neither the version nor `CHANGELOG.md`, so they don't conflict there. The title is what the changelog is
written from later: `feat` is something new, `fix` is a fix, and a `!`, as in `feat!: move the settings file`, marks
something people rely on that stops working.

## Making a release

Only the maintainer decides to release.

1. Read the titles on `main` since the last tag, and write what matters to users into `CHANGELOG.md`, in plain words,
   under the new version and its date. Leave out changes that only matter inside the project.
2. Set the version in the main `Cargo.toml`, and run `cargo check` so that `Cargo.lock` follows.
3. Open a pull request with only that, titled like `build: release 0.22.4-alpha.1`.
4. After the merge and a good nightly run, tag that commit `v0.22.4-alpha.1`. Only the maintainer can make release
   tags, and a published version is never changed. A mistake gets a new version.
5. Make a GitHub release from the tag, with the same text as the changelog. Mark it as a pre-release while the version
   has a suffix.

## Trying a package

`node scripts/package.mjs` makes the packages of the desktop app, Corso, for the machine that it runs on, in
`target/package`: a disk image on a Mac with one of Apple's chips, and a `.deb` and a `.tar.gz` on Linux. On Linux it
needs `dpkg-dev`. Without the next part nothing is signed, and the packages are for trying only.
`node scripts/try-package.mjs <folder>` starts the daemon of one with a made-up home folder.

macOS opens a downloaded app only if Apple knows who made it and has checked it. `scripts/sign-mac.mjs` does both when
two variables of the environment are set. They never belong in a file of this repository:

- `CORSO_SIGNING_IDENTITY` is the "Developer ID Application" certificate in the keychain. With `-`, the app is signed
  without one, to try on the same Mac whether it still runs with Apple's hardened runtime.
- `CORSO_NOTARY_PROFILE` is the name under which `xcrun notarytool store-credentials` keeps a login in the keychain.

A Linux program runs on the system that it was built on and on newer ones, but often not on older ones, because it
needs at least the C library that it was built with. So the packages that people get are made on the oldest system that
they should run on. That is Ubuntu 22.04, as for Paseo's packages, and the script warns on a newer one. GitHub has free
runners for it, also with arm64. Standard updates for 22.04 end in
[May 2027](https://ubuntu.com/about/release-cycle). Then the build can move to 24.04.

Ubuntu 23.10 and later allow Chromium's sandbox only to programs that a file in `/etc/apparmor.d` names. So the `.deb`
adds one for the browser that the app downloads, and takes it away when it is removed. Any program that the person puts
into that folder under the browser's name gets the same permission. With the `.tar.gz`, or with a `XDG_CONFIG_HOME` of
your own, you have to do it yourself: copy `apparmor-rule` from the app's folder to `/etc/apparmor.d/corso-browser`,
change the path in it if yours is another one, and run `sudo apparmor_parser --replace /etc/apparmor.d/corso-browser`.

With `--daemon`, the script makes only the folder `target/package/corso-daemon`: the daemon with everything that it
needs, without the app. The parts belong side by side. `corso-daemon` in it starts the daemon.

The command `corso` is Paseo's own command, which `tools/corso-command` changes in a few places while it is bundled.
When Paseo's version changes, the script stops if one of those places is not there any more.

A crate that brings no license text stops the script. Take the text from the crate's own repository, at the commit that
its package names, and add it to `licenses`.

## The browser

The browser with Chromium is a download of its own. It has one release, with the tag `browser`, which keeps its
address while its files change. Publishing one needs the maintainer's yes each time, like any release.

1. Make an archive on each system: a Mac with Apple's processor, and Linux with glibc 2.35, such as Ubuntu 22.04, for
   x64 and for arm64.

   ```sh
   node browser/build.mjs --test --archive target/browser
   ```

   On a Mac, `CORSO_SIGNING_IDENTITY` and `CORSO_NOTARY_PROFILE` say who signs, as for the app. Add `--edition 2` if this
   Chromium was published before and something of ours changed. A file that people may have under its name already must
   never change.
2. Bring the archives to the Mac with the key, together with `browser-list.json` of the release if there is one. Sign
   the next list there. The number is `SPEAKS` in `clients/corso-browser-link/src/lib.rs`, as it was when the archives
   were built.

   ```sh
   node scripts/browser-list.mjs sign --speaks 1 --after browser-list.json --into next/browser-list.json corso-browser-*.tar.xz
   node scripts/browser-list.mjs check next/browser-list.json
   ```

3. Upload the archives first and the list last, because the apps load what the list names.

Remove an old archive only when no list for any app names it any more.

## The key for the browser

The browser with Chromium is a download of its own, and the app takes only what a signed list names.
[A decision](adr/2026-12-26-show-web-pages-with-chromium-on-desktops.md) says why. Whoever has the key that signs the
list can bring a program to everybody who uses the browser. So it is in the keychain of one Mac, and never in this
repository, on GitHub, in a log or in a message. `clients/corso-browser-download/keys.txt` has its public half, which
everybody may see.

1. On the Mac that will sign, run `node scripts/browser-list.mjs make-key`. It makes the key, puts it into the keychain
   and prints only the public half. It never replaces a key that is there already.
2. Add the public half as a line to `keys.txt`, in a pull request.

**Make a backup at once.** Without the key, no app that people already have takes a new browser any more. Do it yourself
in the Terminal app, and not through an agent, because an agent's commands and what they print are kept:

1. Run `security find-generic-password -a corso -s corso-browser-list -w | pbcopy`. It prints nothing, and the key is
   copied.
2. Open your password manager, make a new entry called "Corso browser list key", paste the key as its password, and
   save.
3. Run `pbcopy < /dev/null`, so that the key is not on the clipboard any more. If you use a program that remembers what
   you copied, remove it there too.

To put it on another Mac, run `security add-generic-password -a corso -s corso-browser-list -w` there, and paste the key
when it asks. `node scripts/browser-list.mjs public-key` then has to print the line in `keys.txt`.

To change the key, add the new public half and keep the old one until the apps that know only the old one are gone. If
somebody else may have the key, remove its line in a new release of the app at once.
