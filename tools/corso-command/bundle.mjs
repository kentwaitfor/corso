#!/usr/bin/env node
// Makes the command `corso` from Paseo's own command, as the record about the packages in docs/adr says: a few files
// without what the command does not use. It gets our data folder and address, and starts our daemon and never Paseo's.
//
//   node tools/corso-command/bundle.mjs --into <folder> [--esbuild <folder with it in node_modules>]

import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

const HERE = import.meta.dirname;
const OWN = path.join(HERE, "own.mjs");
const PLUGIN_HOST = path.join(HERE, "../../crates/corso-plugins/plugin-host");
const RELEASES = "https://github.com/kentwaitfor/corso/releases";

/** The words after "paseo" in hints of what to type. Other places with that name mean Paseo itself. */
const COMMANDS =
  "agent|attach|clone|daemon|heartbeat|hub|import|ls|onboard|open|permit|plugin|project|provider|run|schedule|script|send|speech|status|stop|terminal|usage|wait|workspace|worktree|--help";

/**
 * What changes in Paseo's code, and how often each has to be there. `$own` stands for what `own.mjs` gives. The code is
 * minified, so another version of it can need other changes. The build stops then.
 */
export const CHANGES = [
  { from: /PASEO_HOME \?\? "~\/\.paseo"|PASEO_HOME\?\?"~\/\.paseo"/g, to: "PASEO_HOME ?? $own.usualHome()", times: 3 },
  { from: /(?<=DEFAULT_DAEMON_PORT = |^import a from"node:path";var E=)6767/gm, to: "6869", times: 2 },
  { from: /command:process\.execPath,args:\[\.\.\.\w+\(\w+\),\w+\]/g, to: 'command:$own.daemon(),args:e.foreground?[]:["background"]', times: 1 },
  // It looks for the script that starts Paseo's daemon.
  { from: /let r=h\(\);(?=return await l\(\{home:)/g, to: "", times: 1 },
  { from: /function g\(\)\{if\(process\.platform==="darwin"\)\{let e=\["\/Applications\/Paseo\.app"/g, to: 'function g(){return $own.app();if(process.platform==="darwin"){let e=["/Applications/Paseo.app"', times: 1 },
  { from: /`paseo:\/\$\{/g, to: "`corso:/${", times: 1 },
  { from: /Paseo desktop app not found\. Install it from https:\/\/github\.com\/getpaseo\/paseo\/releases/g, to: `Corso desktop app not found. Install it from ${RELEASES}`, times: 1 },
  { from: /https:\/\/github\.com\/getpaseo\/paseo\/releases\/latest/g, to: RELEASES, times: 1 },
  { from: /\.name\("paseo"\)/g, to: '.name("corso")', times: 1 },
  { from: /\(default: ~\/\.paseo\)/g, to: "(default: ~/.corso)", times: 2 },
  { from: /\(default: 6767\)/g, to: "(default: 6869)", times: 1 },
  { from: new RegExp(`\\bpaseo (?=(?:${COMMANDS})(?![\\w-]))`, "g"), to: "corso " },
];

/** Changes the code of one file, and counts in `found`. */
export function change(code, found) {
  let changed = code;
  for (const [at, { from, to }] of CHANGES.entries()) {
    changed = changed.replace(from, () => {
      found[at] = (found[at] ?? 0) + 1;
      return to;
    });
  }
  return changed.includes("$own.") ? { code: `import * as $own from ${JSON.stringify(OWN)};\n${changed}` } : { code: changed };
}

/** Says which changes did not fit. */
export function missed(found) {
  const wrong = CHANGES.map(({ from, times }, at) => ({ from, times, was: found[at] ?? 0 }));
  return wrong.filter(({ times, was }) => (times === undefined ? was === 0 : was !== times));
}

const PASEOS = /@getpaseo\/(cli\/dist|server\/dist\/server)\/.*\.js$/;

function install() {
  const args = ["ci", "--omit=dev", "--omit=optional", "--ignore-scripts", "--no-audit", "--no-fund"];
  execFileSync("npm", args, { cwd: HERE, stdio: "inherit" });
}

const nearest = (from, name) => {
  for (let folder = from; folder !== path.dirname(folder); folder = path.dirname(folder)) {
    const place = path.join(folder, "node_modules", name);
    if (existsSync(path.join(place, "package.json"))) return place;
  }
  throw new Error(`${name} is not installed.`);
};

/** The packages whose code is in Paseo's command already, as npm publishes it. */
function inside(folder, found = new Set()) {
  if (found.has(folder)) return found;
  found.add(folder);
  const { dependencies = {} } = JSON.parse(readFileSync(path.join(folder, "package.json"), "utf8"));
  // That one stays outside, except for the files that are bundled here.
  const names = Object.keys(dependencies).filter((name) => name !== "@getpaseo/server");
  for (const name of names) inside(nearest(folder, name), found);
  return found;
}

/**
 * Puts the command into `into`: `command/` with the code and `bin/corso`. `esbuild` is a folder where that is installed.
 * Gives the folders of all packages of which something is in it.
 */
export async function bundle({ into, esbuild = PLUGIN_HOST }) {
  install();
  const { build } = createRequire(path.join(path.resolve(esbuild), "package.json"))("esbuild");
  const command = path.join(into, "command");
  rmSync(command, { recursive: true, force: true });
  const found = [];
  const adapt = {
    name: "adapt",
    setup({ onLoad }) {
      onLoad({ filter: PASEOS }, ({ path: file }) => ({ contents: change(readFileSync(file, "utf8"), found).code, loader: "js" }));
    },
  };
  const { metafile } = await build({
    absWorkingDir: HERE,
    entryPoints: { index: path.join(HERE, "entry.mjs") },
    outdir: command,
    bundle: true,
    splitting: true,
    minify: true,
    format: "esm",
    platform: "node",
    target: "node24",
    chunkNames: "[name]-[hash]",
    outExtension: { ".js": ".mjs" },
    // `ws` works without them.
    external: ["bufferutil", "utf-8-validate"],
    banner: { js: 'import { createRequire as $require } from "node:module"; const require = $require(import.meta.url);' },
    logLevel: "warning",
    metafile: true,
    plugins: [adapt],
  });
  const wrong = missed(found);
  if (wrong.length > 0) {
    const each = wrong.map(({ from, times, was }) => `${from}: ${was} times, not ${times ?? "at all"}`);
    throw new Error(`Paseo's command is not the one that the changes were made for.\n${each.join("\n")}`);
  }
  mkdirSync(path.join(into, "bin"), { recursive: true });
  copyFileSync(path.join(HERE, "corso"), path.join(into, "bin/corso"));
  chmodSync(path.join(into, "bin/corso"), 0o755);
  const used = Object.keys(metafile.inputs).map((file) => /^.*node_modules\/(?:@[^/]+\/)?[^/]+/.exec(file)?.[0]);
  const folders = used.filter(Boolean).map((folder) => path.join(HERE, folder));
  return [...new Set([...folders, ...inside(path.join(HERE, "node_modules/@getpaseo/cli"))])];
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const { values } = parseArgs({ options: { into: { type: "string" }, esbuild: { type: "string" } } });
  if (!values.into) throw new Error("Usage: node tools/corso-command/bundle.mjs --into <folder>");
  const into = path.resolve(values.into);
  const packages = await bundle({ ...values, into });
  console.log(`Made ${into}/bin/corso with the code of ${packages.length} packages.`);
}
