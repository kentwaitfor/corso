// What the keys and the double click of CodeMirror take for a word in the languages that have signs in their words, for
// `tests/words.rs`.
//
// node words-original.mjs <a folder with CodeMirror's packages in node_modules> > ../tests/original-words.jsonl

import { registerHooks } from "node:module";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const folder = pathToFileURL(join(resolve(process.argv[2]), "x.js")).href;
registerHooks({
  resolve: (name, context, next) =>
    next(name, /^@codemirror\//.test(name) && !context.parentURL?.includes("/node_modules/") ? { ...context, parentURL: folder } : context),
  // The package keeps what a double click selects for itself.
  load: (url, context, next) => {
    const loaded = next(url, context);
    if (!url.endsWith("@codemirror/view/dist/index.js")) return loaded;
    return { ...loaded, source: `${readFileSync(new URL(url), "utf8")}\nexport { groupAt };` };
  },
});
const { EditorState } = await import("@codemirror/state");
const { EditorView, groupAt } = await import("@codemirror/view");
const { StreamLanguage } = await import("@codemirror/language");
const { deleteGroupBackward, deleteGroupForward } = await import("@codemirror/commands");
const { selectNextOccurrence } = await import("@codemirror/search");
const { perl } = await import("@codemirror/legacy-modes/mode/perl");
const { r } = await import("@codemirror/legacy-modes/mode/r");
const { ruby } = await import("@codemirror/legacy-modes/mode/ruby");

let seed = 20270101;
/** Numbers that are the same each time. */
const random = (below) => {
  seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
  return Math.floor((seed / 2 ** 32) * below);
};
const pick = (list) => list[random(list.length)];

const PIECES = ["$", "$", ".", ".", "$a", "a.b", "a", "b", "x_1", " ", "  ", "\n", "(", "->", "=", "@", "é", "$\u0301", "日本", "😀", "..."];

/** It has no page, so it only knows about the text. */
const viewOf = (state) =>
  Object.create(EditorView.prototype, {
    state: { value: state },
    textDirectionAt: { value: () => 0 },
    viewport: { value: { from: 0, to: state.doc.length } },
    bidiCache: { value: [] },
  });

const press = (command) => (state) => {
  let after = null;
  command({ state, dispatch: (change) => (after = change.state ?? state.update(change).state) });
  return after && [after.doc.toString(), after.selection.main.anchor, after.selection.main.head];
};
const cases = {
  left: (state) => viewOf(state).moveByGroup(state.selection.main, false).head,
  right: (state) => viewOf(state).moveByGroup(state.selection.main, true).head,
  deleteLeft: press(deleteGroupBackward),
  deleteRight: press(deleteGroupForward),
  word: press(selectNextOccurrence),
  // The letter after the place is clicked.
  click: (state) => {
    const { from, to } = groupAt(state, state.selection.main.head, 1);
    return [from, to];
  },
};

for (const [file, mode] of [["a.pl", perl], ["a.r", r], ["a.rb", ruby]]) {
  const language = StreamLanguage.define(mode);
  for (const [name, press] of Object.entries(cases)) {
    for (let count = 0; count < 60; count += 1) {
      let text = "";
      for (let left = 1 + random(12); left > 0; left -= 1) text += pick(PIECES);
      const letters = [...new Intl.Segmenter().segment(text)].map((letter) => letter.index);
      const at = pick(letters);
      const state = EditorState.create({ doc: text, selection: { anchor: at }, extensions: [language] });
      process.stdout.write(`${JSON.stringify([file, text, at, name, press(state)])}\n`);
    }
  }
}
