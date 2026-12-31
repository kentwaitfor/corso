// What Paseo's command asks of us.

import { existsSync, statSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";

/** Our data folder. As in the daemon, the one from before the port was called Corso counts if only that is there. */
export function usualHome(user = homedir()) {
  const [own, old] = [".corso", ".paseo-rs"].map((name) => path.join(user, name));
  return !existsSync(own) && statSync(old, { throwIfNoEntry: false })?.isDirectory() ? old : own;
}

/** On a Mac, programs are in a folder of their own. */
function programs() {
  const contents = path.join(import.meta.dirname, "../..");
  const ofMac = path.join(contents, "MacOS");
  return existsSync(ofMac) ? ofMac : path.join(import.meta.dirname, "..");
}

export const daemon = () => path.join(programs(), "corso-daemon");

/** The app that this command came with, or else one where the packages put it. */
export function app(user = homedir()) {
  const ofMac = process.platform === "darwin";
  const own = ofMac ? path.join(programs(), "../..") : path.join(programs(), "corso");
  const usual = ofMac
    ? ["/Applications/Corso.app", path.join(user, "Applications/Corso.app")]
    : ["/opt/corso/corso"];
  const is = ofMac ? (place) => place.endsWith(".app") && existsSync(place) : existsSync;
  return [own, ...usual].find(is) ?? null;
}
