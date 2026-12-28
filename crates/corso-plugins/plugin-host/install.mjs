#!/usr/bin/env node
// Installs what `host.mjs` needs, beside it or in `--into <folder>`: npm's packages, and the few files of Paseo's server
// that run and compile plugins. npm would install all that the server needs as well, which is several times as much.
//
//   node install.mjs [--into <folder>]
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync } from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";

const HERE = import.meta.dirname;
const FILES = ["host.mjs", "package.json", "package-lock.json", ".npmrc"];
const PROGRAMS = ["plugin-process.js", "compiler-worker.js"].map((name) => `dist/server/server/plugins/${name}`);
/** Imports, exports and dynamic imports of files beside this one. */
const NEAR = /(?:\bfrom|\bimport)\s*\(?\s*["'](\.{1,2}\/[^"']+\.m?js)["']/g;

const { values } = parseArgs({ options: { into: { type: "string", default: HERE } } });
const into = path.resolve(values.into);
const { version, integrity } = JSON.parse(readFileSync(path.join(HERE, "package.json"), "utf8")).paseoServer;
const npm = (args, cwd) => execFileSync("npm", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });

/** The files that these ones load, and themselves. */
function reached(root, starts) {
  const found = new Set(starts);
  for (const file of found) {
    for (const [, near] of readFileSync(path.join(root, file), "utf8").matchAll(NEAR)) {
      found.add(path.join(path.dirname(file), near));
    }
  }
  return found;
}

mkdirSync(into, { recursive: true });
if (into !== HERE) for (const file of FILES) cpSync(path.join(HERE, file), path.join(into, file));
npm(["ci", "--omit=dev", "--ignore-scripts", "--no-audit", "--no-fund"], into);

const work = mkdtempSync(path.join(into, ".server-"));
try {
  const [{ filename }] = JSON.parse(npm(["pack", `@getpaseo/server@${version}`, "--json", "--ignore-scripts"], work));
  const archive = path.join(work, filename);
  const found = `sha512-${createHash("sha512").update(readFileSync(archive)).digest("base64")}`;
  if (found !== integrity) throw new Error(`Paseo's server ${version} is not the expected one: ${found}`);
  execFileSync("tar", ["-xzf", archive, "-C", work]);
  const source = path.join(work, "package");
  const server = path.join(work, "server");
  const texts = ["package.json", "LICENSE", "README.md"].filter((name) => existsSync(path.join(source, name)));
  const files = [...reached(source, PROGRAMS), ...texts];
  for (const file of files) cpSync(path.join(source, file), path.join(server, file));
  const place = path.join(into, "node_modules/@getpaseo/server");
  rmSync(place, { recursive: true, force: true });
  renameSync(server, place);
  console.log(`Installed ${files.length} files of Paseo's server ${version}.`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
