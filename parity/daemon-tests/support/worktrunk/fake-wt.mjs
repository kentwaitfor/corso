// A stand-in for the program `wt`, from Paseo 0.22.4, packages/server/src/server/plugins/worktree-manager.e2e.test.ts.
// It notes in the file WORKTRUNK_LOG what it was asked.
import { execFileSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";

const rawArgs = process.argv.slice(2);
let cwd = process.cwd();
const args = [];
for (let index = 0; index < rawArgs.length; index++) {
  if (rawArgs[index] === "-C" && rawArgs[index + 1]) {
    cwd = path.resolve(rawArgs[++index]);
  } else {
    args.push(rawArgs[index]);
  }
}

const command = args[0];
if (command === "switch") {
  const create = args.includes("--create");
  const baseIdx = args.indexOf("--base");
  const base = baseIdx !== -1 ? args[baseIdx + 1] : undefined;
  const pathIdx = args.indexOf("--path");
  const explicitPath = pathIdx !== -1 ? args[pathIdx + 1] : undefined;
  const skip = new Set(["switch", "--create", "--no-cd", "--yes", "--no-hooks", "--format=json"]);
  if (baseIdx !== -1) {
    skip.add("--base");
    skip.add(base);
  }
  if (pathIdx !== -1) {
    skip.add("--path");
    skip.add(explicitPath);
  }
  const branch = args.find((arg) => !skip.has(arg));
  if (!branch) {
    console.error("missing branch");
    process.exit(1);
  }
  if (!create && !explicitPath && branch === "main") {
    appendFileSync(
      process.env.WORKTRUNK_LOG,
      JSON.stringify({ command: "switch", cwd, branch, action: "existing", args }) + "\n",
    );
    process.stdout.write(JSON.stringify({ path: cwd, branch, action: "existing" }) + "\n");
    process.exit(0);
  }
  const repoName = path.basename(cwd);
  const target =
    explicitPath ?? path.join(path.dirname(cwd), `${repoName}.${branch.replaceAll("/", "-")}`);
  mkdirSync(path.dirname(target), { recursive: true });
  const gitArgs = create
    ? ["worktree", "add", "-b", branch, target, ...(base ? [base] : [])]
    : ["worktree", "add", target, branch];
  execFileSync("git", gitArgs, { cwd, stdio: "pipe" });
  writeFileSync(path.join(target, ".wt-hook-ran"), create ? "pre-start" : "reopen");
  appendFileSync(
    process.env.WORKTRUNK_LOG,
    JSON.stringify({ command: "switch", cwd, branch, base, create, explicitPath, target, args }) + "\n",
  );
  process.stdout.write(JSON.stringify({ path: target, branch, action: "created", created_branch: create }) + "\n");
  if (branch.endsWith("fail-pre-start") && !existsSync(path.join(cwd, ".setup-fixed"))) {
    console.error("pre-start hook failed");
    process.exit(1);
  }
  process.exit(0);
}

if (command === "remove") {
  const target = path.resolve(args.at(-1));
  const keptRefs = execFileSync("git", ["for-each-ref", "--format=%(refname)", "refs/paseo/kept-commits"], {
    cwd,
    encoding: "utf8",
    stdio: "pipe",
  })
    .trim()
    .split("\n")
    .filter(Boolean);
  appendFileSync(
    process.env.WORKTRUNK_LOG,
    JSON.stringify({ command: "remove", cwd, target, args, keptRefsCount: keptRefs.length }) + "\n",
  );
  execFileSync("git", ["worktree", "remove", target, "--force"], { cwd, stdio: "pipe" });
  process.exit(0);
}

if (command === "config" && args[1] === "state" && args[2] === "marker") {
  appendFileSync(
    process.env.WORKTRUNK_LOG,
    JSON.stringify({ command: "marker", cwd, args: args.slice(3) }) + "\n",
  );
  process.exit(0);
}

console.error("unexpected wt command: " + rawArgs.join(" "));
process.exit(1);
