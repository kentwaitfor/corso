// Runs one of Paseo's two plugin programs, unchanged: the one that has a plugin in it, or the one that compiles plugins.
//
// Paseo's daemon talks to them through Node's own channel, which only Node can read. This file gives them the same
// functions on a private pipe, which is file 3. Everything there is a parcel, in both directions:
//   4 bytes  length of the JSON, big-endian
//   4 bytes  length of the raw bytes that follow it
//   JSON     one of Paseo's messages. "$bytes" names the field that the raw bytes belong in
//   bytes
// The first parcel is for this file: {type: "start", program: "plugin" | "compiler", bundle}, where `bundle` is the
// plugin's compiled JavaScript.
//
// {kind: "manifest", directory, version} is for this file too. It checks a plugin's manifest before anything is compiled,
// and leaves out whether it fits the daemon if there is no version.
import { Socket } from "node:net";
import path from "node:path";

const PROGRAMS = { plugin: "plugin-process.js", compiler: "compiler-worker.js" };
const PASEO = path.join(import.meta.dirname, "node_modules/@getpaseo/server/dist/server/server/plugins");

/** Messages with an `input` that may be anything. JSON leaves out `undefined`, and Paseo refuses them without the field. */
const WITH_INPUT = new Set(["invoke", "subscribe", "hook", "tool.call", "usage.fetch"]);

const pipe = new Socket({ fd: 3, readable: true, writable: true });

/** A JavaScript string can hold half of a character, which Rust's JSON parser refuses. Errors would come out empty. */
function plain(_key, value) {
  if (typeof value === "string") return value.toWellFormed();
  if (value instanceof Error) return { name: value.name, message: value.message, stack: value.stack };
  return value;
}

function pack(message) {
  // By Paseo's rule, bytes are the whole value of a field and never inside one.
  const field = Object.keys(message).find((name) => message[name] instanceof Uint8Array);
  const bytes = field ? message[field] : new Uint8Array();
  const json = Buffer.from(JSON.stringify(field ? { ...message, [field]: undefined, $bytes: field } : message, plain));
  const lengths = Buffer.alloc(8);
  lengths.writeUInt32BE(json.length, 0);
  lengths.writeUInt32BE(bytes.length, 4);
  return Buffer.concat([lengths, json, bytes]);
}

async function* parcels() {
  let chunks = [];
  let size = 0;
  const take = (length) => {
    const all = chunks.length === 1 ? chunks[0] : Buffer.concat(chunks);
    chunks = [all.subarray(length)];
    size -= length;
    return all.subarray(0, length);
  };
  let lengths = null;
  for await (const chunk of pipe) {
    chunks.push(chunk);
    size += chunk.length;
    while (true) {
      if (!lengths) {
        if (size < 8) break;
        const start = take(8);
        lengths = [start.readUInt32BE(0), start.readUInt32BE(4)];
      }
      if (size < lengths[0] + lengths[1]) break;
      const { $bytes: field, ...message } = JSON.parse(take(lengths[0]).toString());
      const bytes = take(lengths[1]);
      // A copy, because the rest of the chunk is somebody else's.
      yield field ? { ...message, [field]: new Uint8Array(bytes) } : message;
      lengths = null;
    }
  }
}

function disconnected() {
  if (!process.connected) return;
  process.connected = false;
  process.nextTick(() => process.emit("disconnect"));
}

process.connected = true;
process.send = (message, done) => {
  if (process.connected) return pipe.write(pack(message), (error) => done?.(error ?? null));
  process.nextTick(() => done?.(new Error("The daemon is gone")));
  return false;
};
process.disconnect = () => {
  pipe.end(() => pipe.destroy());
  disconnected();
};
// The end of the pipe says that the daemon is gone.
pipe.on("error", disconnected);

async function readManifest({ directory, version }) {
  try {
    const { readPluginManifest } = await import(path.join(PASEO, "manifest.js"));
    const { assertPluginCompatibility } = await import("@getpaseo/protocol/plugin-requirements");
    const manifest = await readPluginManifest(directory);
    if (version) assertPluginCompatibility({ ...manifest, version, runtime: "daemon" });
    process.send({ kind: "result", value: { manifest } });
  } catch (error) {
    process.send({ kind: "error", error });
  }
}

let bundle;
try {
  for await (const message of parcels()) {
    if (message.type === "start") {
      bundle = message.bundle;
      const program = path.join(PASEO, PROGRAMS[message.program]);
      // Paseo's program only runs if Node was started with it.
      process.argv[1] = program;
      await import(program);
    } else if (message.kind === "manifest") {
      await readManifest(message);
    } else {
      if (message.type === "initialize") message.bundle = bundle;
      if (WITH_INPUT.has(message.type) && !("input" in message)) message.input = undefined;
      process.emit("message", message);
    }
  }
} catch (error) {
  // `disconnect` destroys the pipe while it is being read.
  if (process.connected) throw error;
}
disconnected();
