// Runs before Paseo's command. It shows that our folder is meant, where Paseo knows only a variable of its own.

const { CORSO_HOME } = process.env;
if (CORSO_HOME !== undefined) process.env.PASEO_HOME = CORSO_HOME;
delete process.env.CORSO_HOME;

const { runCli } = await import("@getpaseo/cli/dist/run.js");
process.exitCode = await runCli(process.argv.slice(2), { nodeArgv: [process.execPath, "corso"] });
