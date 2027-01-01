#!/usr/bin/env node
// Signs the list of browsers that the app may download. The app takes nothing that such a list does not name.
//
//   node scripts/browser-list.mjs make-key      once, on the Mac that signs: makes the key and prints its public half
//   node scripts/browser-list.mjs public-key    prints the public half again
//   node scripts/browser-list.mjs sign --speaks <number> --into <file> [--after <last list>] <archive>...
//   node scripts/browser-list.mjs check <file>  tells what is in a list, if one of our keys signed it
//
// The private half never leaves the keychain of that Mac, except for the maintainer's own backup. Nothing here prints it
// or takes it as an argument, where other programs could see it. docs/releases.md says how to keep it.

import { execFileSync } from "node:child_process";
import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, sign, verify } from "node:crypto";
import { createReadStream, existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { pipeline } from "node:stream/promises";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

/** Where the app has the public halves, one in each line. */
const KEYS = path.join(import.meta.dirname, "../clients/corso-browser-download/keys.txt");
const KEYCHAIN = ["-a", "corso", "-s", "corso-browser-list"];
/** Another keychain than the usual one, to try this without touching that. */
const ELSEWHERE = process.env.CORSO_TRIAL_KEYCHAIN ? [process.env.CORSO_TRIAL_KEYCHAIN] : [];
/** The app puts it before the list too. So a signature for anything else never counts for a list. */
const PURPOSE = "corso-browser-list/1\n";

// What stands before the 32 bytes of a key in the usual formats, as RFC 8410 has it.
const PRIVATE = Buffer.from("302e020100300506032b657004220420", "hex");
const PUBLIC = Buffer.from("302a300506032b6570032100", "hex");

const isKey = (text) => /^[0-9a-f]{64}$/.test(text);

const privateKey = (seed) =>
  createPrivateKey({ key: Buffer.concat([PRIVATE, Buffer.from(seed, "hex")]), format: "der", type: "pkcs8" });

const publicKey = (half) =>
  createPublicKey({ key: Buffer.concat([PUBLIC, Buffer.from(half, "hex")]), format: "der", type: "spki" });

const lastBytes = (key, type) => key.export({ format: "der", type }).subarray(-32).toString("hex");

export const publicHalf = (seed) => lastBytes(createPublicKey(privateKey(seed)), "spki");

/** Gives the file that the app reads. */
export function signed(list, seed) {
  const text = JSON.stringify(list);
  const signature = sign(null, Buffer.from(PURPOSE + text), privateKey(seed)).toString("base64");
  return `${JSON.stringify({ list: text, signature })}\n`;
}

/** Gives the list in such a file, if one of these keys signed it. */
export function opened(file, halves) {
  const { list, signature } = JSON.parse(file);
  const text = Buffer.from(PURPOSE + list);
  const isOurs = halves.some((half) => verify(null, text, publicKey(half), Buffer.from(signature, "base64")));
  if (!isOurs) throw new Error("None of our keys signed this list.");
  return JSON.parse(list);
}

/** Reads the public halves that the app knows. */
export function ours(text) {
  const halves = text.split("\n").filter((line) => line && !line.startsWith("#"));
  const wrong = halves.find((half) => !isKey(half));
  if (wrong) throw new Error(`This is no key: ${wrong}`);
  return halves;
}

/** What the name of an archive tells, such as corso-browser-156.0.8078.149-linux-x64.tar.xz. */
export function named(file) {
  const parts = /^corso-browser-(\d+\.\d+\.\d+\.\d+)(?:-\d+)?-(linux-x64|linux-arm64|darwin-arm64)\.tar\.[gx]z$/.exec(file);
  if (!parts) throw new Error(`${file} does not say which Chromium it has and what it is for.`);
  return { version: parts[1], system: parts[2] };
}

/** The next list. New builds replace those for the same system and the same apps, and older apps keep theirs. */
export function following(last, builds) {
  const isReplaced = (old) => builds.some((build) => build.system === old.system && build.speaks === old.speaks);
  const kept = (last?.builds ?? []).filter((old) => !isReplaced(old));
  return { number: (last?.number ?? 0) + 1, builds: [...kept, ...builds] };
}

async function measured(archive, speaks) {
  const sum = createHash("sha256");
  await pipeline(createReadStream(archive), sum);
  const file = path.basename(archive);
  const { version, system } = named(file);
  return { system, speaks, version, file, size: statSync(archive).size, sha256: sum.digest("hex") };
}

function secret() {
  // It prints a hint when there is none, and the key only to us.
  const seed = execFileSync("security", ["find-generic-password", ...KEYCHAIN, "-w", ...ELSEWHERE], { encoding: "utf8" }).trim();
  if (!isKey(seed)) throw new Error("What the keychain has is no key.");
  return seed;
}

function makeKey() {
  const seed = lastBytes(generateKeyPairSync("ed25519").privateKey, "pkcs8");
  // Its commands come from the standard input, so that the key is no argument. An item that is there already stays.
  const command = `add-generic-password ${KEYCHAIN.join(" ")} -l "Corso: signs the list of browsers" -w ${seed} ${ELSEWHERE.join("")}\n`;
  execFileSync("security", ["-i"], { input: command, stdio: ["pipe", "ignore", "inherit"] });
  if (secret() !== seed) throw new Error("The keychain has another key already, and it was left as it is.");
  return publicHalf(seed);
}

async function signList(archives, { speaks, into, after }) {
  if (!/^\d+$/.test(speaks ?? "") || !into || !archives.length) throw new Error("It needs --speaks, --into and archives.");
  if (existsSync(into)) throw new Error(`${into} is there already.`);
  const halves = ours(readFileSync(KEYS, "utf8"));
  const last = after && opened(readFileSync(after, "utf8"), halves);
  const builds = [];
  for (const archive of archives) builds.push(await measured(archive, Number(speaks)));
  const file = signed(following(last, builds), secret());
  // Nobody can use a list that the app refuses.
  opened(file, halves);
  writeFileSync(into, file);
}

function tell(file) {
  const { number, builds } = opened(readFileSync(file, "utf8"), ours(readFileSync(KEYS, "utf8")));
  console.log(`List ${number}`);
  for (const build of builds) console.log(`  ${build.file}, ${build.size} bytes, for apps that speak ${build.speaks}`);
}

async function main() {
  const { values: options, positionals } = parseArgs({
    allowPositionals: true,
    options: { speaks: { type: "string" }, into: { type: "string" }, after: { type: "string" } },
  });
  const [command, ...files] = positionals;
  if (command === "make-key") console.log(makeKey());
  else if (command === "public-key") console.log(publicHalf(secret()));
  else if (command === "sign") await signList(files, options);
  else if (command === "check" && files.length === 1) tell(files[0]);
  else throw new Error("It takes make-key, public-key, sign or check.");
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    await main();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
