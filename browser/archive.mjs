// Makes what people download from the built browser. The app finds the program at the top of the unpacked archive.

import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { copyFile, mkdir, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import path from "node:path";

import { crates, holds, licenseEntry, remapped, warnOfNewSystem } from "../scripts/package.mjs";
import { entitlements, notarize, signing } from "../scripts/sign-mac.mjs";

const ROOT = path.resolve(import.meta.dirname, "..");
const PROGRAM = "corso-browser-host";

const run = (command, args, options) => execFileSync(command, args, { stdio: "inherit", ...options });

/** `version` is CEF's, which ends with that of Chromium. `scripts/browser-list.mjs` reads the name. */
export function archiveName(version, edition, system = `${process.platform}-${process.arch}`) {
  const chromium = /chromium-([\d.]+)$/.exec(version)?.[1];
  if (!chromium) throw new Error(`${version} does not say which Chromium it is.`);
  if (edition !== undefined && !/^[1-9]\d*$/.test(edition)) throw new Error("An edition is a number.");
  return `corso-browser-${chromium}${edition ? `-${edition}` : ""}-${system}.tar.xz`;
}

/** For `cargo` and for C++: keeps the folders of the builder out of the programs. */
export function withoutPlaces() {
  const home = homedir();
  return {
    CARGO_ENCODED_RUSTFLAGS: remapped(ROOT, home, process.env.CARGO_HOME).join("\x1f"),
    CXXFLAGS: `-ffile-prefix-map=${home}=/builder -ffile-prefix-map=${ROOT}=/source`,
  };
}

/** Stops if the name of the builder could be in a program. */
export function holdsNoPlace(folder, programs) {
  for (const program of programs) {
    const bytes = readFileSync(program);
    const found = [homedir(), ROOT, folder].find((place) => holds(bytes, place));
    if (found) throw new Error(`${path.basename(program)} holds the path of the folder that it was built in.`);
  }
}

/** Chromium's own are in CREDITS.html. These are for what we add to it. */
export async function addLicenses(folder) {
  const entries = new Set(crates(path.join(ROOT, "browser"), PROGRAM).map(licenseEntry));
  await writeFile(path.join(folder, "THIRD_PARTY_LICENSES.txt"), [...entries].join(`\n${"-".repeat(80)}\n\n`));
  await copyFile(path.join(ROOT, "LICENSE"), path.join(folder, "LICENSE"));
}

/** Chromium compiles JavaScript and shaders while it runs, in these two helpers. Nothing else may make new code. */
const COMPILES = / \((Renderer|GPU)\)\.app$/;

/** Signs from the inside to the outside, because each signature covers what is in it, and has Apple check the whole. */
export async function signBrowser(app, who, work) {
  const how = signing(who);
  const inside = path.join(app, "Contents/Frameworks");
  const parts = readdirSync(inside).map((name) => path.join(inside, name));
  const framework = parts.find((part) => part.endsWith(".framework"));
  const libraries = path.join(framework, "Libraries");
  for (const name of readdirSync(libraries).filter((file) => file.endsWith(".dylib"))) {
    run("codesign", [...how, path.join(libraries, name)]);
  }
  run("codesign", [...how, framework]);
  const withRights = async (part) => {
    // Without somebody's name, nothing tells the system that the library belongs to the program.
    const names = [...(COMPILES.test(part) ? ["allow-jit"] : []), ...(who.isTrial ? ["disable-library-validation"] : [])];
    const file = path.join(work, "browser.entitlements");
    await writeFile(file, entitlements(names));
    run("codesign", [...how, ...(names.length ? ["--entitlements", file] : []), part]);
  };
  for (const helper of parts.filter((part) => part.endsWith(".app"))) await withRights(helper);
  await withRights(app);
  run("codesign", ["--verify", "--deep", "--strict", app]);
  if (who.profile) await notarize(app, who, work);
}

/** Nothing in it tells who made it or on which machine. */
export async function pack(folder, into, name) {
  if (process.platform === "linux") warnOfNewSystem();
  await mkdir(into, { recursive: true });
  const archive = path.join(into, name);
  await rm(archive, { force: true });
  const isMac = process.platform === "darwin";
  const owner = isMac
    ? ["--uid", "0", "--gid", "0", "--uname", "root", "--gname", "root", "--no-xattrs", "--no-mac-metadata"]
    : ["--owner=0", "--group=0", "--numeric-owner", "--mode=u=rwX,go=rX"];
  const names = isMac ? [`${PROGRAM}.app`] : readdirSync(folder).sort();
  // As small as it gets. It takes a few minutes, and everybody downloads it.
  const env = { ...process.env, XZ_OPT: "-9 -T0", COPYFILE_DISABLE: "1" };
  const small = isMac ? ["--options", "xz:compression-level=9,xz:threads=0"] : [];
  run("tar", ["-cJf", archive, ...owner, ...small, "-C", folder, ...names], { env });
  return archive;
}
