// A Git repository with a plugin, and stand-ins for the servers that a daemon gets plugins from.
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { createServer, type RequestListener, type ServerResponse, type IncomingMessage } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";

export const PLUGIN = "managed-example";
const MANIFEST = JSON.stringify({ id: PLUGIN, requirements: { paseo: ">=0.4.0" } });
const SERVER = "export default () => () => {};\n";

/** A folder that is gone after the test. */
export async function testFolder(clean: (() => Promise<unknown>)[]): Promise<string> {
  const folder = await realpath(await mkdtemp(path.join(tmpdir(), "paseo-plugin-sources-")));
  clean.push(() => rm(folder, { recursive: true, force: true }));
  return folder;
}

export class PluginRepository {
  readonly folder: string;

  private constructor(folder: string) {
    this.folder = folder;
  }

  /** `inside` is the plugin's folder in the repository. */
  static async create(folder: string, inside = "."): Promise<PluginRepository> {
    await mkdir(folder, { recursive: true });
    const repository = new PluginRepository(folder);
    repository.git("init", "-q", "-b", "main");
    await repository.commit({
      [path.join(inside, "paseo-plugin.json")]: MANIFEST,
      [path.join(inside, "index.server.ts")]: SERVER,
    });
    return repository;
  }

  get url(): string {
    return pathToFileURL(this.folder).href;
  }

  get head(): string {
    return this.git("rev-parse", "HEAD");
  }

  git(...args: string[]): string {
    return gitIn(this.folder, ...args);
  }

  /** Writes files and commits everything. Gives the commit. */
  async commit(files: Record<string, string>, ...more: string[]): Promise<string> {
    for (const [name, text] of Object.entries(files)) {
      await mkdir(path.dirname(path.join(this.folder, name)), { recursive: true });
      await writeFile(path.join(this.folder, name), text);
    }
    this.git("add", "-A");
    this.git("commit", "-qm", "Change the plugin", ...more);
    return this.head;
  }
}

export function gitIn(cwd: string, ...args: string[]): string {
  const who = ["-c", "user.name=Paseo Tests", "-c", "user.email=paseo@example.test"];
  return execFileSync("git", [...who, ...args], { cwd, encoding: "utf8" }).trim();
}

/** Starts a server on this machine that stops after the test. Gives its address without a slash at the end. */
export async function serve(clean: (() => Promise<unknown>)[], listener: RequestListener): Promise<string> {
  const server = createServer(listener);
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  clean.push(async () => {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  });
  return `http://127.0.0.1:${(server.address() as { port: number }).port}`;
}

/** Git's own server for the repositories in `root`, for the user "fixture" with the password "fake-secret". */
export function gitServer(root: string, posts: string[]): RequestListener {
  const right = `Basic ${Buffer.from("fixture:fake-secret").toString("base64")}`;
  return (request, response) => {
    if (request.headers.authorization !== right) {
      response.writeHead(401, { "WWW-Authenticate": 'Basic realm="fixture"' }).end();
      return;
    }
    const { pathname, search } = new URL(request.url!, "http://localhost");
    if (request.method === "POST") posts.push(pathname);
    void answerGit(root, pathname, search.slice(1), request, response).catch(() => response.writeHead(500).end());
  };
}

async function answerGit(root: string, pathname: string, query: string, request: IncomingMessage, response: ServerResponse) {
  const child = spawn("git", ["http-backend"], {
    env: {
      ...process.env,
      GIT_PROJECT_ROOT: root,
      GIT_HTTP_EXPORT_ALL: "1",
      GIT_PROTOCOL: String(request.headers["git-protocol"] ?? ""),
      PATH_INFO: pathname,
      QUERY_STRING: query,
      REQUEST_METHOD: request.method,
      CONTENT_TYPE: request.headers["content-type"] ?? "",
      HTTP_CONTENT_ENCODING: String(request.headers["content-encoding"] ?? ""),
      REMOTE_USER: "fixture",
    },
    stdio: ["pipe", "pipe", "ignore"],
  });
  const closed = once(child, "close");
  request.pipe(child.stdin);
  const output: Buffer[] = [];
  for await (const chunk of child.stdout) output.push(chunk as Buffer);
  await closed;
  const data = Buffer.concat(output);
  const end = data.indexOf("\r\n\r\n");
  if (end < 0) throw new Error("git http-backend failed");
  for (const line of data.subarray(0, end).toString().split("\r\n")) {
    const colon = line.indexOf(":");
    const [name, value] = [line.slice(0, colon), line.slice(colon + 1).trim()];
    if (name.toLowerCase() === "status") response.statusCode = Number(value.slice(0, 3));
    else response.setHeader(name, value);
  }
  response.end(data.subarray(end + 4));
}
