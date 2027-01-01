// Signs the Mac app and has Apple check it, so that macOS opens it after a download. As in Paseo's app, every program in
// it runs with Apple's hardened runtime, and gets only the exceptions that it needs.
//
// Who signs is not in this repository. Two variables of the environment name it:
//
//   CORSO_SIGNING_IDENTITY   a "Developer ID Application" certificate in the keychain, by its name or its fingerprint.
//                            A "-" signs without one, to try it on this machine.
//   CORSO_NOTARY_PROFILE     a login that `xcrun notarytool store-credentials` keeps in the keychain

import { execFileSync } from "node:child_process";
import { closeSync, openSync, readdirSync, readSync } from "node:fs";
import { rm, writeFile } from "node:fs/promises";
import path from "node:path";

const run = (command, args) => execFileSync(command, args, { stdio: "inherit" });

/**
 * What Node may do. It compiles JavaScript while it runs, and plugins can bring libraries that others signed. Paseo's
 * plugins run with the same three.
 */
const FOR_NODE = ["allow-jit", "allow-unsigned-executable-memory", "disable-library-validation"];

export const entitlements = (names) => `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
${names.map((name) => `  <key>com.apple.security.cs.${name}</key><true/>\n`).join("")}</dict>
</plist>
`;

/** Gives who signs, or nothing if nobody does. Half of it would make an app that other Macs refuse. */
export function signer({ CORSO_SIGNING_IDENTITY: identity, CORSO_NOTARY_PROFILE: profile }) {
  if (!identity && !profile) return undefined;
  if (!identity) throw new Error("CORSO_NOTARY_PROFILE needs CORSO_SIGNING_IDENTITY too.");
  const isTrial = identity === "-";
  if (isTrial && profile) throw new Error("Apple does not check an app that nobody signed.");
  if (!isTrial && !profile) throw new Error("CORSO_SIGNING_IDENTITY needs CORSO_NOTARY_PROFILE too.");
  return { identity, profile, isTrial };
}

/** The first bytes of programs and libraries of a Mac, for one kind of processor and for several. */
const MACH_O = ["cffaedfe", "cafebabe"];

export function isProgram(file) {
  const start = Buffer.alloc(4);
  const open = openSync(file, "r");
  try {
    readSync(open, start, 0, 4, 0);
  } finally {
    closeSync(open);
  }
  return MACH_O.includes(start.toString("hex"));
}

/** All programs and libraries in a folder, wherever npm put them. */
export function programsIn(folder) {
  const files = readdirSync(folder, { recursive: true, withFileTypes: true }).filter((file) => file.isFile());
  return files.map((file) => path.join(file.parentPath, file.name)).filter(isProgram);
}

/** What `codesign` is told for every program. */
export const signing = ({ identity, isTrial }) =>
  // Only Apple's clock makes a signature last longer than the certificate.
  ["--force", "--options", "runtime", isTrial ? "--timestamp=none" : "--timestamp", "--sign", identity];

/** Signs what is inside the app first, because the signature of the app covers it. */
export async function sign(app, who, work) {
  const exceptions = path.join(work, "node.entitlements");
  await writeFile(exceptions, entitlements(FOR_NODE));
  const node = path.join(app, "Contents/MacOS/node");
  const how = signing(who);
  for (const program of programsIn(app)) {
    run("codesign", [...how, ...(program === node ? ["--entitlements", exceptions] : []), program]);
  }
  run("codesign", [...how, app]);
  run("codesign", ["--verify", "--deep", "--strict", app]);
}

/** Has Apple check the app, and puts Apple's answer into it, so that a Mac without a connection opens it too. */
export async function notarize(app, { profile }, work) {
  const archive = path.join(work, "to-check.zip");
  run("ditto", ["-c", "-k", "--keepParent", app, archive]);
  const answer = execFileSync(
    "xcrun",
    ["notarytool", "submit", archive, "--keychain-profile", profile, "--wait", "--output-format", "json"],
    { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] },
  );
  await rm(archive);
  const { id, status } = JSON.parse(answer);
  if (status !== "Accepted") {
    run("xcrun", ["notarytool", "log", id, "--keychain-profile", profile]);
    throw new Error(`Apple did not accept the app: ${status}.`);
  }
  run("xcrun", ["stapler", "staple", app]);
  run("spctl", ["--assess", "--type", "execute", app]);
}
