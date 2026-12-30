// From Paseo 0.22.4, packages/server/src/server/plugins/closed-provider-session.e2e.test.ts and lifecycle.e2e.test.ts:
// the programs of plugins that are AI providers.

/** How the provider ends the conversation that had the first turn. */
export type CloseMode =
  /** The first turn completes, and then the provider closes the conversation by itself. */
  | "after-turn"
  /** The first turn fails, and the provider closes the conversation because of it. */
  | "after-failed-turn"
  /** The provider answers the second message by closing the conversation. */
  | "on-next-prompt";

export const closingProvider = (mode: CloseMode) => `import type {
  ProviderEvent,
  ProviderInput,
  ProviderRegistration,
} from "@getpaseo/plugin/server/provider";

const CAPABILITIES = ["prompt.message", "session.persistence"];
const MODE = ${JSON.stringify(mode)};

const provider: ProviderRegistration = {
  id: "closing-provider",
  label: "Closing provider",
  async connect() {
    let listener: ((event: ProviderEvent) => void) | null = null;
    const emit = (event: ProviderEvent) => listener?.(event);
    let turn = 0;
    const closed = new Set<string>();
    return {
      version: 1,
      capabilities: CAPABILITIES,
      async send(input: ProviderInput) {
        if (input.type === "catalog") {
          emit({
            type: "catalog",
            requestId: input.requestId,
            catalog: {
              models: [{ id: "closing-model", label: "Closing model" }],
              modes: [],
              thinkingOptions: [],
              defaultModel: "closing-model",
            },
          });
          return;
        }
        if (input.type === "session.open") {
          emit({
            type: "session.opened",
            requestId: input.requestId,
            sessionId: input.sessionId,
            capabilities: CAPABILITIES,
            restoration: "core",
            persistence: { version: 1, data: { token: "root" } },
            cwd: input.config.cwd,
          });
          emit({ type: "session.ready", requestId: input.requestId, sessionId: input.sessionId });
          return;
        }
        if (input.type === "session.prompt") {
          turn += 1;
          if (MODE === "on-next-prompt" && turn === 2) {
            closed.add(input.sessionId);
            emit({ type: "session.closed", sessionId: input.sessionId });
            return;
          }
          const turnId = "turn-" + turn;
          emit({
            type: "session.prompt_result",
            sessionId: input.sessionId,
            clientMessageId: input.prompt.clientMessageId,
            result: { type: "turn", turnId },
          });
          emit({ type: "session.turn", sessionId: input.sessionId, turnId, state: "started" });
          if (MODE === "after-failed-turn" && turn === 1) {
            emit({ type: "session.turn", sessionId: input.sessionId, turnId, state: "failed", error: { message: "Provider turn failed" } });
            emit({ type: "session.closed", sessionId: input.sessionId, error: { message: "Provider turn failed" } });
            return;
          }
          emit({
            type: "timeline.item",
            sessionId: input.sessionId,
            item: { type: "assistant_message", id: "answer-" + turn, text: "Done " + turn },
          });
          emit({ type: "session.turn", sessionId: input.sessionId, turnId, state: "completed" });
          if (MODE === "after-turn" && turn === 1) {
            emit({ type: "session.closed", sessionId: input.sessionId });
          }
          return;
        }
        if (input.type === "session.close") {
          if (!closed.has(input.sessionId)) emit({ type: "session.closed", sessionId: input.sessionId });
        }
        if ("requestId" in input) {
          emit({ type: "request.completed", requestId: input.requestId });
        }
      },
      onEvent(next: (event: ProviderEvent) => void) {
        listener = next;
        return () => {
          if (listener === next) listener = null;
        };
      },
      async close() {},
    };
  },
};

export default function contribute(server: { registerProvider(p: ProviderRegistration): void }) {
  server.registerProvider(provider);
  return () => undefined;
}`;

/** Notes each call in one file, and reads from the other how to answer when it has to close: ok, fail or fail-and-crash. */
export const flakyProvider = (files: { calls: string; control: string }) => `import { appendFileSync, readFileSync } from "node:fs";
import type {
  ProviderEvent,
  ProviderInput,
  ProviderRegistration,
} from "@getpaseo/plugin/server/provider";

const CAPABILITIES = ["prompt.message", "session.persistence"];
const CALLS = ${JSON.stringify(files.calls)};
const CONTROL = ${JSON.stringify(files.control)};
const log = (call: string) => appendFileSync(CALLS, call + "\\n");

const provider: ProviderRegistration = {
  id: "closing-provider",
  label: "Flaky close provider",
  async connect() {
    let listener: ((event: ProviderEvent) => void) | null = null;
    const emit = (event: ProviderEvent) => listener?.(event);
    let turn = 0;
    return {
      version: 1,
      capabilities: CAPABILITIES,
      async send(input: ProviderInput) {
        if (input.type === "catalog") {
          emit({
            type: "catalog",
            requestId: input.requestId,
            catalog: {
              models: [{ id: "closing-model", label: "Closing model" }],
              modes: [],
              thinkingOptions: [],
              defaultModel: "closing-model",
            },
          });
          return;
        }
        if (input.type === "session.open") {
          log("open");
          emit({
            type: "session.opened",
            requestId: input.requestId,
            sessionId: input.sessionId,
            capabilities: CAPABILITIES,
            restoration: "core",
            persistence: { version: 1, data: { token: "root" } },
            cwd: input.config.cwd,
          });
          emit({ type: "session.ready", requestId: input.requestId, sessionId: input.sessionId });
          return;
        }
        if (input.type === "session.prompt") {
          log("prompt");
          turn += 1;
          const turnId = "turn-" + turn;
          emit({
            type: "session.prompt_result",
            sessionId: input.sessionId,
            clientMessageId: input.prompt.clientMessageId,
            result: { type: "turn", turnId },
          });
          emit({ type: "session.turn", sessionId: input.sessionId, turnId, state: "started" });
          emit({
            type: "timeline.item",
            sessionId: input.sessionId,
            item: { type: "assistant_message", id: "answer-" + process.pid + "-" + turn, text: "Done " + readFileSync(CALLS, "utf8").split("\\n").filter((call) => call === "prompt").length },
          });
          emit({ type: "session.turn", sessionId: input.sessionId, turnId, state: "completed" });
          return;
        }
        if (input.type === "session.close") {
          log("close");
          const behavior = readFileSync(CONTROL, "utf8").trim();
          if (behavior !== "ok") {
            emit({ type: "request.failed", requestId: input.requestId, error: { message: "Simulated close failure" } });
            if (behavior === "fail-and-crash") setTimeout(() => process.exit(1), 50);
            return;
          }
          emit({ type: "session.closed", sessionId: input.sessionId });
        }
        if ("requestId" in input) {
          emit({ type: "request.completed", requestId: input.requestId });
        }
      },
      onEvent(next: (event: ProviderEvent) => void) {
        listener = next;
        return () => {
          if (listener === next) listener = null;
        };
      },
      async close() {},
    };
  },
};

export default function contribute(server: { registerProvider(p: ProviderRegistration): void }) {
  server.registerProvider(provider);
  return () => undefined;
}`;

export interface ShutdownProviderOptions {
  acknowledgeClose?: boolean;
  /** More lines for the plugin's start. */
  hooks?: string;
  /** Write to the plugin's log how each conversation opens. */
  reportOpen?: boolean;
  /** Catalogs for this folder never come. The file is written when one is not wanted any more. */
  hangingCatalog?: { cwd: string; marker: string };
}

export const shutdownProvider = (options: ShutdownProviderOptions = {}) => `import { appendFileSync, writeFileSync } from "node:fs";
import type {
  ProviderEvent,
  ProviderInput,
  ProviderRegistration,
} from "@getpaseo/plugin/server/provider";

const CAPABILITIES = ["prompt.message", "session.persistence", "request.cancel"];
const HANGING_CATALOG = ${JSON.stringify(options.hangingCatalog ?? null)};
const hungRequests = new Set<string>();

const provider: ProviderRegistration = {
  id: "shutdown-provider",
  label: "Shutdown provider",
  async connect() {
    let listener: ((event: ProviderEvent) => void) | null = null;
    const emit = (event: ProviderEvent) => listener?.(event);
    let turn = 0;
    return {
      version: 1,
      capabilities: CAPABILITIES,
      async send(input: ProviderInput) {
        if (input.type === "request.cancel") {
          if (HANGING_CATALOG && hungRequests.delete(input.requestId)) writeFileSync(HANGING_CATALOG.marker, input.requestId);
          return;
        }
        if (input.type === "catalog" && HANGING_CATALOG && input.cwd === HANGING_CATALOG.cwd) {
          hungRequests.add(input.requestId);
          return;
        }
        if (input.type === "catalog") {
          emit({
            type: "catalog",
            requestId: input.requestId,
            catalog: {
              models: [{ id: "shutdown-model", label: "Shutdown model" }],
              modes: [],
              thinkingOptions: [],
              defaultModel: "shutdown-model",
            },
          });
          return;
        }
        if (input.type === "session.open") {
          if (${JSON.stringify(options.reportOpen ?? false)}) console.log(JSON.stringify({ hook: "provider.open", config: input.config }));
          emit({
            type: "session.opened",
            requestId: input.requestId,
            sessionId: input.sessionId,
            capabilities: CAPABILITIES,
            restoration: "core",
            persistence: { version: 1, data: { token: "root" } },
            cwd: input.config.cwd,
          });
          emit({ type: "session.ready", requestId: input.requestId, sessionId: input.sessionId });
          return;
        }
        if (input.type === "session.prompt") {
          turn += 1;
          const turnId = "turn-" + turn;
          emit({
            type: "session.prompt_result",
            sessionId: input.sessionId,
            clientMessageId: input.prompt.clientMessageId,
            result: { type: "turn", turnId },
          });
          emit({ type: "session.turn", sessionId: input.sessionId, turnId, state: "started" });
          emit({
            type: "timeline.item",
            sessionId: input.sessionId,
            item: { type: "assistant_message", id: "answer-" + turn, text: "Done" },
          });
          emit({ type: "session.turn", sessionId: input.sessionId, turnId, state: "completed" });
          return;
        }
        if (input.type === "session.close") {
          if (!${JSON.stringify(options.acknowledgeClose ?? true)}) return;
          emit({ type: "session.closed", sessionId: input.sessionId });
        }
        if ("requestId" in input) {
          emit({ type: "request.completed", requestId: input.requestId });
        }
      },
      onEvent(next: (event: ProviderEvent) => void) {
        listener = next;
        return () => {
          if (listener === next) listener = null;
        };
      },
      async close() {},
    };
  },
};

export default function contribute(server: { registerProvider(p: ProviderRegistration): void }) {
  server.registerProvider(provider);
${options.hooks ?? ""}
  return () => undefined;
}`;
