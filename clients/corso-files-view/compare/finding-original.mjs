// What the find bar and F3 of Paseo's editor do along with Vim's keys, for `tests/editor.rs`. Each line is a text, the
// steps, and what there was to see after each of them. Needs `npm ci` in parity.
//
// node finding-original.mjs <a folder with CodeMirror's packages and @replit/codemirror-vim in node_modules>
//   <a folder with Paseo's source> > ../tests/original-finding.jsonl

import { createRequire } from "node:module";
import { join, resolve } from "node:path";

const require = createRequire(new URL("../../../parity/package.json", import.meta.url));
const { chromium } = require("playwright");
const { buildSync } = require("esbuild");

const [packages, paseo] = process.argv.slice(2, 4).map((folder) => resolve(folder));
const model = join(paseo, "packages/app/src/file-panels/source/find/model.web.ts");
const bundle = buildSync({
  stdin: {
    contents: `
      export { EditorState } from "@codemirror/state";
      export { EditorView, keymap } from "@codemirror/view";
      export { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
      export { getCM, vim } from "@replit/codemirror-vim";
      export { FileFindModel } from ${JSON.stringify(model)};`,
    resolveDir: packages,
  },
  nodePaths: [join(packages, "node_modules")],
  bundle: true,
  format: "iife",
  globalName: "original",
  write: false,
}).outputFiles[0].text;

const CODE = "one two\nOne.two\nthree (one)\none/two\n";
/** `vim` are keys in the text, `click` goes to its end, and `find` and `with` write in the fields of the bar. */
const CASES = [
  [CODE, ["vim /one\n", "f3", "f3", "f3", "f3", "f3", "shift-f3", "shift-f3"]],
  [CODE, ["vim /one\n", "vim <Esc>", "f3", "vim <Esc>", "vim n", "f3"]],
  [CODE, ["vim ?o.e\n", "f3", "shift-f3", "vim n", "shift-f3"]],
  [CODE, ["vim /o.e\n", "open", "next", "next", "previous", "close", "f3"]],
  [CODE, ["vim /one\\.\n", "open", "next", "with 1", "next"]],
  [CODE, ["vim /^one\n", "open", "next", "replace", "replace", "replace all"]],
  [CODE, ["vim /(one)\n", "open", "replace all"]],
  [CODE, ["vim /\\(one\\|two\\)\n", "open", "next", "replace", "next"]],
  [CODE, ["vim /One\n", "f3", "open", "find one", "close", "f3", "vim n", "vim n", "f3"]],
  [CODE, ["vim *", "f3", "f3", "open", "close", "vim j0", "vim #", "f3"]],
  [CODE, ["vim /one\n", "open", "find two", "close", "vim n", "f3", "vim /\n", "vim /three\n", "f3"]],
  [CODE, ["open", "find two", "with 2", "close", "vim /one\n", "open", "find two", "replace"]],
  [CODE, ["open", "find two", "close", "f3", "vim <Esc>", "vim /one<Esc>", "f3"]],
  [CODE, ["vim /one\n", "open", "find two", "close", "vim <Esc>", "vim :noh\n", "vim <Esc>", "f3"]],
  [CODE, ["vim /two\n", "vim ggvee", "open", "next", "close", "f3"]],
  [CODE, ["vim /two\n", "vim jj0wve", "open", "next", "close", "f3"]],
  [CODE, ["vim /two\n", "vim jj0wv", "open", "next", "close", "f3"]],
  [CODE, ["vim /two\n", "vim ggVj", "open", "next", "close", "f3"]],
  [CODE, ["vim /two\n", "vim G0kve", "open", "next", "close", "f3"]],
  [CODE, ["vim /two\n", "vim G0kv$", "open", "next", "close", "f3"]],
  [CODE, ["vim :%s/two/2/\n", "f3", "f3", "vim u", "f3"]],
  [CODE, ["vim /\\(\n", "f3"]],
  [CODE, ["vim /one\n", "vim /one}\n", "f3", "f3"]],
  [CODE, ["f3", "click", "vim gg0/one\n", "next", "vim /t..\n", "next", "previous"]],
  [CODE, ["open", "find one", "with 1", "click", "vim gg0/two\n", "next", "replace"]],
  [CODE, ["open", "find one", "click", "vim gg0/two\n", "vim <Esc>", "f3", "open", "find o", "next"]],
  [CODE, ["vim /\\n\n", "f3", "f3", "open", "previous", "next"]],
  [CODE, ["vim /x*\n", "f3", "f3", "open", "replace", "replace all", "next"]],
  [CODE, ["vim /three\n", "open", "next", "replace", "replace", "close", "vim x"]],
  [CODE, ["open", "find three", "with 3", "replace", "next", "close", "vim x"]],
  [CODE, ["vim /two\n", "vim /one", "vim <Esc>", "f3", "vim n"]],
  [CODE, ["vim /nothing\n", "f3", "open", "next", "close", "f3"]],
  ["a\n\nb\n\n\nc", ["vim /^$\n", "f3", "f3", "open", "next", "replace", "replace all"]],
  ["a  b\n  \n c", ["vim /\\s+\n", "f3", "f3", "f3", "f3", "shift-f3", "open", "replace", "replace all"]],
  ["\u{1f600} é \u{1f600}e\n日本 é", ["vim /é\n", "f3", "f3", "f3", "vim gg0/.\n", "f3", "open", "replace all"]],
];

const browser = await chromium.launch();
for (const [text, steps] of CASES) {
  const page = await browser.newPage();
  page.on("pageerror", (error) => process.stderr.write(`${error}\n`));
  await page.setContent(`<div id="host" style="width: 600px; height: 400px"></div>`);
  await page.addScriptTag({ content: bundle });
  const seen = await page.evaluate(play, [text, steps]);
  process.stdout.write(`${JSON.stringify([text, steps, seen])}\n`);
  await page.close();
}
await browser.close();

/** Runs in the page. */
async function play([text, steps]) {
  const { EditorState, EditorView, FileFindModel, defaultKeymap, getCM, history, historyKeymap, keymap, vim } = original;
  const find = new FileFindModel();
  const view = new EditorView({
    parent: document.getElementById("host"),
    state: EditorState.create({
      doc: text,
      extensions: [vim(), find.extension, history(), keymap.of([...defaultKeymap, ...historyKeymap])],
    }),
  });
  const cm = getCM(view);
  let mode = "normal";
  cm.on("vim-mode-change", (change) => (mode = change.mode));
  const NAMES = { "\n": ["Enter", 13], "<Esc>": ["Escape", 27] };
  /** What a browser does with a key. */
  function press(name) {
    const [key, keyCode] = NAMES[name] ?? [name, name.toUpperCase().charCodeAt(0)];
    const event = { key, keyCode, which: keyCode, bubbles: true, cancelable: true, shiftKey: /^[A-Z]$/.test(key) };
    const field = () => cm.state.dialog?.querySelector("input");
    const input = field();
    const isLeft = (input ?? view.contentDOM).dispatchEvent(new KeyboardEvent("keydown", event));
    if (isLeft && input && key.length === 1) input.value += key;
    (field() ?? view.contentDOM).dispatchEvent(new KeyboardEvent("keyup", event));
  }
  const f3 = (shiftKey) =>
    view.contentDOM.dispatchEvent(new KeyboardEvent("keydown", { key: "F3", keyCode: 114, shiftKey, bubbles: true, cancelable: true }));
  /** One letter after the other, in the place of what is there. */
  const write = (text, put) => [...text].forEach((_, at, letters) => put(letters.slice(0, at + 1).join("")));
  const STEPS = {
    vim: (keys) => keys.match(/<\w+>|[^]/gu).forEach(press),
    f3: () => f3(false),
    "shift-f3": () => f3(true),
    open: () => find.open(view),
    close: () => find.close(),
    next: () => find.next(),
    previous: () => find.previous(),
    find: (text) => write(text, find.setSearch),
    with: (text) => write(text, find.setReplacement),
    replace: () => find.replace(),
    "replace all": () => find.replaceAll(),
    click: () => view.dispatch({ selection: { anchor: view.state.doc.length }, userEvent: "select.pointer" }),
  };
  view.focus();
  const seen = [];
  for (const step of steps) {
    const own = Object.keys(STEPS).find((key) => key === step) ?? step.split(" ", 1)[0];
    STEPS[own](own === step ? "" : step.slice(own.length + 1));
    await new Promise((done) => setTimeout(done, 120));
    const head = view.state.selection.main.head;
    const line = view.state.doc.lineAt(head);
    const { open, query, replacement, current, total } = find.getSnapshot();
    seen.push([`${line.number}:${head - line.from + 1}`, mode.toUpperCase(), open ? [query, replacement, current, total] : null, view.state.doc.toString()]);
  }
  return seen;
}
