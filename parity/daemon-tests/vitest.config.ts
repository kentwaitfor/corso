import { availableParallelism } from "node:os";
import { defineConfig } from "vitest/config";

// The time limits are those of Paseo's own configuration. Each test has a daemon of its own, so files can run
// side by side. Most of a test is waiting, so they take three quarters of the cores. More than six were not tried.
const filesAtOnce = Math.min(6, Math.ceil(availableParallelism() * 0.75));

const SPEED = "tests/**/*.perf.e2e.test.ts";

export default defineConfig({
  test: {
    // `run.ts` runs the tests of speed after all others, so that these don't slow them down.
    projects: [
      { extends: true, test: { name: "usual", include: ["tests/**/*.e2e.test.ts"], exclude: [SPEED] } },
      { extends: true, test: { name: "speed", include: [SPEED] } },
    ],
    testTimeout: 30_000,
    hookTimeout: 60_000,
    setupFiles: ["support/own-environment.ts"],
    pool: "forks",
    maxWorkers: filesAtOnce,
    // The Git of the tests themselves reaches no other machine either.
    env: { GIT_ALLOW_PROTOCOL: "file" },
  },
});
