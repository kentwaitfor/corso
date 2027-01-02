#!/usr/bin/env node
// Makes the packages of the desktop app, for the machine that it runs on: a disk image on a Mac with one of Apple's
// chips, and a .deb and a .tar.gz on Linux. The app for Macs is signed if sign-mac.mjs hears who signs. Without that,
// it is only for trying it out.
//
//   node scripts/package.mjs
//   --into <folder>    put them there and not in target/package
//   --node <program>   pack this Node instead of downloading the fixed one
//   --no-build         take the app and the daemon that were built before
//   --folder           stop when everything is in one folder, before packing it
//   --daemon           only the folder with the daemon and what it needs, without the app

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createWriteStream, existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { chmod, copyFile, cp, mkdir, rename, rm, symlink, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import path from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

import { bundle as bundleCommand } from "../tools/corso-command/bundle.mjs";
import { notarize, sign, signer } from "./sign-mac.mjs";

const ROOT = path.dirname(import.meta.dirname);
/** What the app calls itself. */
const own = (constant) => {
  const names = readFileSync(path.join(ROOT, "clients/corso-content/src/own.rs"), "utf8");
  return names.match(new RegExp(`^pub const ${constant}: &str = "(.+)";$`, "m"))[1];
};
export const NAME = own("NAME");
export const PACKAGE = own("SHORT_NAME");
export const SCHEME = own("SCHEME");
const ID = `io.github.kentwaitfor.${PACKAGE}`;
const HOME_PAGE = "https://github.com/kentwaitfor/corso";
const SUMMARY = "Runs coding agents on your machines, in one app";
const ICONS = path.join(ROOT, "assets/icon");
/** The oldest one that Paseo's app runs on. */
const OLDEST_MACOS = "13.0";
/** The C library of Ubuntu 22.04, on which Paseo makes its packages. A program needs at least the one that it was built with. */
const OLDEST_GLIBC = "2.35";

/** Claude's helper runs in it. */
const NODE = {
  version: "24.24.0",
  sha256: {
    "darwin-arm64": "b44dda7ea8b483f634fc68905757ce3f75f20a52467d748a12dfc364eb605960",
    "linux-x64": "e18f625c59096773a08eabc889e41a9b44a265478ca3ad36441b66f8216dde17",
    "linux-arm64": "1d72b6c0f94bed300f455af7a57c373b1b899cf6768c51176b336a200db5de31",
  },
};

const run = (command, args, options) => execFileSync(command, args, { stdio: "inherit", ...options });
const read = (command, args, options) =>
  execFileSync(command, args, { encoding: "utf8", maxBuffer: 2 ** 28, ...options });

/** What the packages are called, in the way of Paseo's own. */
export function fileNames(version, architecture) {
  const start = `${NAME.replaceAll(" ", "-")}-${version}`;
  const debian = architecture === "x64" ? "amd64" : architecture;
  return {
    dmg: `${start}-${architecture}.dmg`,
    deb: `${start}-${debian}.deb`,
    tar: `${start}-${architecture}.tar.gz`,
  };
}

/** Debian sorts `1.0~alpha` before `1.0`, but `1.0-alpha` after it. */
export const debianVersion = (version) => version.replace("-", "~");

export const infoPlist = (version) => `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>${NAME}</string>
  <key>CFBundleDisplayName</key><string>${NAME}</string>
  <key>CFBundleIdentifier</key><string>${ID}</string>
  <key>CFBundleExecutable</key><string>${PACKAGE}</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version.split("-")[0]}</string>
  <key>CFBundleVersion</key><string>${version.split("-")[0]}</string>
  <key>LSMinimumSystemVersion</key><string>${OLDEST_MACOS}</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key><string>${NAME}</string>
      <key>CFBundleURLSchemes</key><array><string>${SCHEME}</string></array>
    </dict>
  </array>
</dict>
</plist>
`;

export const desktopEntry = () => `[Desktop Entry]
Type=Application
Name=${NAME}
Comment=${SUMMARY}
Exec=/opt/${PACKAGE}/${PACKAGE} %U
Icon=${PACKAGE}
Terminal=false
Categories=Development;
MimeType=x-scheme-handler/${SCHEME};
StartupWMClass=${PACKAGE}
`;

export const control = ({ version, architecture, kilobytes, needs }) => `Package: ${PACKAGE}
Version: ${debianVersion(version)}
Architecture: ${architecture === "x64" ? "amd64" : architecture}
Maintainer: The ${PACKAGE} project <noreply@github.com>
Installed-Size: ${kilobytes}
Depends: ${needs}
Section: devel
Priority: optional
Homepage: ${HOME_PAGE}
Description: ${SUMMARY}
 The app brings the daemon that runs the agents, and the Node that the daemon
 needs for Claude. The programs of the agents are not in it.
`;

/** Ubuntu 23.10 and later allow Chromium's sandbox only to programs that a file like this one names. */
export const sandboxRule = (name, program) => `abi <abi/4.0>,
include <tunables/global>

profile ${name} "${program}" flags=(unconfined) {
  userns,
}
`;

/** The app downloads its browser into the home folder. A rule can't know of an `XDG_CONFIG_HOME` somewhere else. */
export const DOWNLOADED_BROWSER = `@{HOME}/.config/${PACKAGE}/browser-program/*/corso-browser-host`;
const RULE = `${PACKAGE}-browser`;
const RULE_PLACE = `/etc/apparmor.d/${RULE}`;

/** Ubuntu 22.04 doesn't know such a rule and doesn't need it. There it would only be an error at each start. */
export const afterInstall = () => `#!/bin/sh
set -e
rule=/opt/${PACKAGE}/apparmor-rule
case "$1" in
  configure | abort-remove)
    if apparmor_parser --skip-kernel-load --skip-cache "$rule" >/dev/null 2>&1; then
      cp "$rule" ${RULE_PLACE}
      if [ -e /sys/kernel/security/apparmor/profiles ]; then
        apparmor_parser --replace ${RULE_PLACE} || echo "The browser of ${NAME} may only work after a restart." >&2
      fi
    else
      rm -f ${RULE_PLACE}
    fi
    ;;
esac
`;

export const beforeRemoval = () => `#!/bin/sh
set -e
if [ "$1" = remove ] && [ -e ${RULE_PLACE} ]; then
  apparmor_parser --remove ${RULE_PLACE} >/dev/null 2>&1 || true
  rm -f ${RULE_PLACE}
fi
`;

/** The texts of packages that come without one, from their own repositories. */
const COLLECTED = path.join(ROOT, "licenses");
const collected = JSON.parse(readFileSync(path.join(COLLECTED, "packages.json"), "utf8"));
/** Neither the package nor its repository has a text. The list then names only the license. */
const TEXTLESS = ["seahash@4.1.0"];

/** The licenses of one package, as a part of the list. A package without them stops the build. */
export function licenseEntry({ name, version, license, texts }) {
  const id = `${name}@${version}`;
  const all = texts.length > 0 ? texts : (collected[id] ?? []).map((file) => readFileSync(path.join(COLLECTED, file), "utf8"));
  if (all.length === 0 && !(license && TEXTLESS.includes(id))) {
    throw new Error(`${id} (${license ?? "no license"}) has no license text. Add the one of its repository to licenses/.`);
  }
  const head = `${name} ${version}\nLicense: ${license ?? "see below"}\n`;
  return [head, ...all.map((text) => `${text.trim()}\n`)].join("\n");
}

/**
 * Whether a program holds the path of a folder. The builder's home folder often has a name in it. Only the builder's own
 * folders are looked for: Node's program holds one of the people who built it, and the daemon holds an example.
 */
export const holds = (program, folder) => program.includes(`${folder}/`);

const LICENSE_FILE = /^(licen[cs]e|copying|notice|copyright|unlicense)/i;

function licenseTexts(folder) {
  const files = readdirSync(folder, { withFileTypes: true }).filter((file) => file.isFile() && LICENSE_FILE.test(file.name));
  return files.map((file) => readFileSync(path.join(folder, file.name), "utf8"));
}

/** The crates that end up in a program, without those that only build or test it. */
export function crates(workspace, program) {
  const locked = ["--locked", "--manifest-path", path.join(workspace, "Cargo.toml")];
  const tree = read("cargo", ["tree", ...locked, "-p", program, "-e", "normal", "--prefix", "none", "-f", "{p}"]);
  const used = new Set(tree.split("\n").map((line) => line.split(" ").slice(0, 2).join(" ")));
  const { packages } = JSON.parse(read("cargo", ["metadata", ...locked, "--format-version", "1"]));
  return packages
    .filter((each) => each.source && used.has(`${each.name} v${each.version}`))
    .map((each) => ({ ...each, texts: licenseTexts(path.dirname(each.manifest_path)) }));
}

function* npmPackages(modules) {
  for (const entry of existsSync(modules) ? readdirSync(modules) : []) {
    if (entry.startsWith(".")) continue;
    const folder = path.join(modules, entry);
    if (entry.startsWith("@")) {
      yield* npmPackages(folder);
      continue;
    }
    yield npmPackage(folder);
    yield* npmPackages(path.join(folder, "node_modules"));
  }
}

/** Claude Code is not ours to choose: the daemon starts the one that the person has. */
export const isClaudeCode = (name) => /^@anthropic-ai\/claude-(code|agent-sdk-)/.test(name);

async function addHelper(folder) {
  const source = path.join(ROOT, "crates/corso-claude/claude-helper");
  await mkdir(folder, { recursive: true });
  for (const file of readdirSync(source).filter((name) => name !== "node_modules")) {
    await copyFile(path.join(source, file), path.join(folder, file));
  }
  // npm brings Claude Code as an optional part of the SDK.
  run("npm", ["ci", "--omit=dev", "--omit=optional", "--ignore-scripts", "--no-audit", "--no-fund"], { cwd: folder });
  const packages = [...npmPackages(path.join(folder, "node_modules"))];
  const claude = packages.find(({ name }) => isClaudeCode(name));
  if (claude) throw new Error(`${claude.name} may not be in the package.`);
  return packages;
}

/** What plugins in TypeScript run on. */
async function addPluginHost(folder) {
  run("node", [path.join(ROOT, "crates/corso-plugins/plugin-host/install.mjs"), "--into", folder]);
  return [...npmPackages(path.join(folder, "node_modules"))];
}

/** One package of npm, without those inside it. */
function npmPackage(folder) {
  const { name, version, license } = JSON.parse(readFileSync(path.join(folder, "package.json"), "utf8"));
  return { name, version, license, texts: licenseTexts(folder) };
}

/** The command `corso`. Agents look for it under Paseo's name, which only the daemon's own terminals find. */
async function addCommand(resources) {
  const packages = await bundleCommand({ into: resources, esbuild: path.join(resources, "plugin-host") });
  await rm(path.join(resources, "bin/paseo"), { force: true });
  await symlink(PACKAGE, path.join(resources, "bin/paseo"));
  return packages.map(npmPackage);
}

/** Gives Node's program and its license. */
async function node(chosen, work) {
  if (chosen) return { program: path.resolve(chosen), texts: ["This Node was chosen by hand. Its license is in Node's own package."] };
  const system = `${process.platform}-${process.arch}`;
  const name = `node-v${NODE.version}-${system}`;
  const folder = path.join(work, name);
  if (!existsSync(folder)) {
    console.log(`Downloading ${name}`);
    const answer = await fetch(`https://nodejs.org/dist/v${NODE.version}/${name}.tar.xz`);
    if (!answer.ok) throw new Error(`The download failed with ${answer.status}.`);
    const archive = path.join(work, `${name}.tar.xz`);
    await pipeline(Readable.fromWeb(answer.body), createWriteStream(archive));
    const found = createHash("sha256").update(readFileSync(archive)).digest("hex");
    if (found !== NODE.sha256[system]) {
      await rm(archive);
      throw new Error(`${name} is not the expected one: its SHA-256 is ${found}. It was removed.`);
    }
    const fresh = `${folder}.part`;
    await rm(fresh, { recursive: true, force: true });
    await mkdir(fresh);
    run("tar", ["-xJf", archive, "-C", fresh, "--strip-components=1", `${name}/bin/node`, `${name}/LICENSE`]);
    await rename(fresh, folder);
    await rm(archive);
  }
  return { program: path.join(folder, "bin/node"), texts: licenseTexts(folder) };
}

/** Rust writes the places of the source into a program, and with them the name of the person who built it. */
export function remapped(root, home, cargo = path.join(home, ".cargo")) {
  // The last one that fits is the one that counts.
  const places = [[home, "/builder"], [cargo, "/cargo"], [root, "/source"]];
  return places.map(([from, to]) => `--remap-path-prefix=${from}=${to}`);
}

function build(programs) {
  const env = {
    ...process.env,
    CARGO_ENCODED_RUSTFLAGS: remapped(ROOT, homedir(), process.env.CARGO_HOME).join("\x1f"),
    CARGO_PROFILE_RELEASE_STRIP: "symbols",
  };
  const cargo = (cwd, program) => run("cargo", ["build", "--locked", "--release", "-p", program], { cwd, env });
  for (const [name, workspace] of Object.entries(programs)) cargo(workspace, name);
}

/** Our programs, with the workspace of each. */
const DAEMON = { "corso-daemon": ROOT };
const ALL = { ...DAEMON, "corso-app": path.join(ROOT, "clients") };

/** Puts `own` and everything that they need to start into two folders, which are one and the same on Linux. */
async function fill({ own = ALL, programs, resources, options, work }) {
  await mkdir(programs, { recursive: true });
  await mkdir(resources, { recursive: true });
  const { program: ownNode, texts } = await node(options.node, work);
  // People see the app under its own name, so its program has that name too.
  const built = Object.entries(own).map(([name, workspace]) => [
    name === "corso-app" ? PACKAGE : name,
    path.join(workspace, "target/release", name),
  ]);
  for (const [name, file] of [...built, ["node", ownNode]]) {
    await copyFile(file, path.join(programs, name));
    await chmod(path.join(programs, name), 0o755);
    const program = readFileSync(path.join(programs, name));
    if ([homedir(), ROOT].some((folder) => holds(program, folder))) {
      throw new Error(`${name} holds the path of the folder that it was built in.`);
    }
  }
  const packages = [
    ...Object.entries(own).flatMap(([name, workspace]) => crates(workspace, name)),
    ...(await addHelper(path.join(resources, "claude-helper"))),
    ...(await addPluginHost(path.join(resources, "plugin-host"))),
    ...(await addCommand(resources)),
    { name: "Node.js", version: options.node ? "chosen by hand" : NODE.version, license: "MIT", texts },
  ];
  const entries = new Set(packages.map(licenseEntry));
  await writeFile(path.join(resources, "THIRD_PARTY_LICENSES.txt"), [...entries].join(`\n${"-".repeat(80)}\n\n`));
  for (const file of ["LICENSE", "THIRD_PARTY_NOTICES.md"]) {
    await copyFile(path.join(ROOT, file), path.join(resources, file));
  }
}

async function daemonOnly({ options, into, work }) {
  const folder = path.join(into, "corso-daemon");
  await rm(folder, { recursive: true, force: true });
  await fill({ own: DAEMON, programs: folder, resources: folder, options, work });
  return [folder];
}

async function forMac({ version, options, into, work }) {
  const who = signer(process.env);
  const image = path.join(work, "image");
  const app = path.join(image, `${NAME}.app`);
  const contents = path.join(app, "Contents");
  await rm(image, { recursive: true, force: true });
  await fill({ programs: path.join(contents, "MacOS"), resources: path.join(contents, "Resources"), options, work });
  await writeFile(path.join(contents, "Info.plist"), infoPlist(version));
  await copyFile(path.join(ICONS, "icon.icns"), path.join(contents, "Resources/icon.icns"));
  if (who) await sign(app, who, work);
  if (who?.profile) await notarize(app, who, work);
  if (options.folder) return [image];
  await symlink("/Applications", path.join(image, "Applications"));
  const file = path.join(into, fileNames(version, process.arch).dmg);
  run("hdiutil", ["create", "-quiet", "-ov", "-volname", NAME, "-srcfolder", image, "-format", "ULMO", file]);
  return [file];
}

/** Whether programs that are built with this C library may not start on the oldest system. */
export const isTooNew = (glibc) => glibc.localeCompare(OLDEST_GLIBC, "en", { numeric: true }) > 0;

export function warnOfNewSystem() {
  const { glibcVersionRuntime: glibc } = process.report.getReport().header;
  if (!glibc || !isTooNew(glibc)) return;
  console.warn(`These packages may not start on systems older than this one, which has glibc ${glibc}.`);
  console.warn(`Packages for other people have to be made with glibc ${OLDEST_GLIBC}, such as on Ubuntu 22.04.`);
}

/**
 * What the programs need from the system. The last ones are only looked for while the app runs. GPUI draws with Vulkan,
 * and with OpenGL through libEGL where that is missing.
 */
function needs(work, programs) {
  const folder = path.join(work, "needs");
  run("mkdir", ["-p", path.join(folder, "debian")]);
  run("touch", [path.join(folder, "debian/control")]);
  const found = read("dpkg-shlibdeps", ["-O", ...programs], { cwd: folder });
  return [found.trim().replace("shlibs:Depends=", ""), "libegl1", "libvulkan1", "libwayland-client0"].join(", ");
}

/** Only the owner may change files, whatever the machine that makes the package allows for new ones. */
const readableForAll = (folder) => run("chmod", ["-R", "u=rwX,go=rX", folder]);

const kilobytes = (folder) => Number(read("du", ["-sk", folder]).split("\t")[0]);

async function forLinux({ version, options, into, work }) {
  warnOfNewSystem();
  const root = path.join(work, "root");
  const app = path.join(root, "opt", PACKAGE);
  await rm(root, { recursive: true, force: true });
  await fill({ programs: app, resources: app, options, work });
  if (options.folder) return [app];
  await copyFile(path.join(ICONS, "512.png"), path.join(app, "icon.png"));
  await writeFile(path.join(app, "apparmor-rule"), sandboxRule(RULE, DOWNLOADED_BROWSER));
  const names = fileNames(version, process.arch);
  const tar = path.join(into, names.tar);
  readableForAll(root);
  run("tar", ["-czf", tar, "--owner=0", "--group=0", "-C", path.join(root, "opt"), PACKAGE]);

  const entries = path.join(root, "usr/share/applications");
  await mkdir(entries, { recursive: true });
  await writeFile(path.join(entries, `${PACKAGE}.desktop`), desktopEntry());
  for (const size of [16, 32, 48, 64, 128, 256, 512]) {
    const folder = path.join(root, `usr/share/icons/hicolor/${size}x${size}/apps`);
    await mkdir(folder, { recursive: true });
    await copyFile(path.join(ICONS, `${size}.png`), path.join(folder, `${PACKAGE}.png`));
  }
  const programs = [PACKAGE, "corso-daemon", "node"].map((name) => path.join(app, name));
  const about = { version, architecture: process.arch, kilobytes: kilobytes(root), needs: needs(work, programs) };
  await mkdir(path.join(root, "DEBIAN"));
  await writeFile(path.join(root, "DEBIAN/control"), control(about));
  await writeFile(path.join(root, "DEBIAN/postinst"), afterInstall(), { mode: 0o755 });
  await writeFile(path.join(root, "DEBIAN/prerm"), beforeRemoval(), { mode: 0o755 });
  readableForAll(root);
  const deb = path.join(into, names.deb);
  run("dpkg-deb", ["--root-owner-group", "--build", root, deb]);
  return [tar, deb];
}

async function main() {
  const { values: options } = parseArgs({
    options: {
      into: { type: "string", default: path.join(ROOT, "target/package") },
      node: { type: "string" },
      build: { type: "boolean", default: true },
      folder: { type: "boolean", default: false },
      daemon: { type: "boolean", default: false },
    },
    allowNegative: true,
  });
  const system = `${process.platform}-${process.arch}`;
  if (!NODE.sha256[system]) throw new Error(`There is no package for ${system}.`);
  const version = /^version = "(.+)"$/m.exec(readFileSync(path.join(ROOT, "clients/Cargo.toml"), "utf8"))[1];
  const into = path.resolve(options.into);
  const work = path.join(into, "work");
  await mkdir(work, { recursive: true });
  if (options.build) build(options.daemon ? DAEMON : ALL);
  const forSystem = process.platform === "darwin" ? forMac : forLinux;
  const make = options.daemon ? daemonOnly : forSystem;
  for (const made of await make({ version, options, into, work })) {
    const size = statSync(made).isFile() ? `, ${(statSync(made).size / 1e6).toFixed(0)} MB` : "";
    console.log(`Made ${made}${size}`);
  }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    await main();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
