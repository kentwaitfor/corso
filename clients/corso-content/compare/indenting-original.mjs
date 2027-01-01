// How CodeMirror indents lines in the languages that it reads line by line, for `tests/indenting.rs`. It uses the copy
// of the languages that parity installs, and another folder with CodeMirror's commands in node_modules:
//
//   npm ci --prefix parity
//   node indenting-original.mjs <the folder> > ../tests/original-indenting.jsonl

import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

// All of them have to use the same copies.
const parity = pathToFileURL(resolve(import.meta.dirname, "../../../parity/x.js")).href;
const commands = pathToFileURL(join(resolve(process.argv[2]), "x.js")).href;
const from = (name, parent) => {
  if (name === "@codemirror/commands") return commands;
  return /^@(codemirror|lezer|getpaseo)\//.test(name) && !parent?.includes("/parity/") ? parity : parent;
};
registerHooks({
  resolve: (name, context, next) => next(name, { ...context, parentURL: from(name, context.parentURL) }),
});
const { getLanguageForFile } = await import("@getpaseo/highlight");
const { EditorState } = await import("@codemirror/state");
const { ensureSyntaxTree, indentOnInput } = await import("@codemirror/language");
const { indentSelection, insertBlankLine, insertNewlineAndIndent } = await import("@codemirror/commands");

const SAMPLES = resolve(import.meta.dirname, "../../../crates/corso-highlight/tests/samples");
const CASES = 24;

/** What is written at the start of a line, and what the samples do not have. */
const LANGUAGES = {
  dart: [["}", "{", "{}", "{a", "case 1:", "case 1", "default:"], "switch (a) {\n  case 1:\n  b();\n  default:\n    c(d,\n      e);\n}\nfoo(\n  a,\n);\nvar x =\n1;\nif (a)\nb();\nelse\nc();\nvar s = '${\na}';\nfinal f = [1,\n2];\nx = {\n'a': 1, }\n"],
  groovy: [["}", "{", "{}"], "def f = { x ->\n  x +\n  1\n}\nfoo {\nbar(1,\n2)\nif (a)\nb\nelse\nc\n}\ndef m = [\na: 1,\n]\nreturn\nx\ndef s = \"${\na}\"\n"],
  kt: [["}", "{", "{}", "case a:", "default:", "else"], "val x = a +\nb\nfoo\n  .bar()\n  .baz {\n  it\n}\nfun f(\na: Int,\nb: Int) =\na\nwhen (x) {\n1 -> 2\nelse -> {\n3 }\n}\nclass A(val b: Int) : C(b),\nD {\n}\n"],
  lua: [["end", "until", "else", "elseif", "}", ")", "x}"], "if a then\nb()\nelseif c then\nd()\nelse\ne()\nend\nlocal t = {\na = 1,\n}\nrepeat\nf(function()\ng()\nend)\nuntil h\n"],
  r: [["}", ")"], "if (a) {\nb\n} else if (c)\nd\nelse\ne\nf <- function(a,\nb) {\na[1,\n2]\n}\nwhile (x)\nfor (y in z)\nw\nx <- \"a\nb\"\nfoo(\nbar = 1\n)\n"],
  rb: [["end", "rescue", "elsif", "else", "}", "when", "]"], "class A\ndef b\nif c\nd\nelsif e\nf\nelse\ng\nend\nx = if y then z end\nend\nfoo do |a|\nbar +\nbaz\nend\nbegin\na\nrescue B\nc\nend\ncase x\nwhen 1\ny\nend\nz = {\na: 1,\n}\nend\n"],
  scala: [["}", "{", "{}", "case a:"], "def f(x: Int,\ny: Int) = {\nx match {\ncase 1 =>\n2\n}\nlist.map { z =>\nz\n}\nif (a)\nb\n}\nfoo(\na\n)\n"],
  sql: [[")"], "SELECT a, (b +\nc),\nd IN (\nSELECT 1\n)\nFROM t\nWHERE (a = 'x(' AND\nb = [1,\n2])\n/* (\n */ AND c\n"],
  swift: [["}", ")", "]"], "func f(a: Int,\nb: Int) {\nguard a else {\nreturn\n}\nlet x = [ // a\n1,\n2\n]\nfoo(\na\n)\nbar { b in\nc\n}\n}\nlet s = \"\\(a\n)\"\n"],
};

let seed = 20270101;
/** Numbers that are the same each time. */
const random = (below) => {
  seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
  return Math.floor((seed / 2 ** 32) * below);
};
const pick = (list) => list[random(list.length)];

/** Some lines of a file, sometimes with a mistake in them, and often not indented as they should be. */
function part(code) {
  const lines = code.split("\n");
  const start = random(3) ? random(lines.length) : 0;
  const some = lines.slice(start, start + 2 + random(14));
  const indents = ["", "  ", "\t", "   ", " \t "];
  const moved = random(2) ? some.map((line) => (random(3) ? line : pick(indents) + line.trimStart())) : some;
  let text = moved.join("\n");
  for (let left = random(3); left > 0; left -= 1) {
    const at = random(text.length + 1);
    const added = pick(["", "", "(", ")", "{", "}", "[", "]", "()", "{}", "\n", "\t", "  ", "\u{1f600}"]);
    text = text.slice(0, at) + added + text.slice(at + (added ? 0 : 1));
  }
  return text.isWellFormed() ? text : part(code);
}

/** Places beside brackets and at both ends of lines matter more than others. */
function places(text) {
  const near = [...text.matchAll(/[()[\]{}]|$/gm)].flatMap(({ index }) => [index, Math.min(index + 1, text.length)]);
  const starts = [...text.matchAll(/^[ \t]*/gm)].map(({ index, 0: spaces }) => index + spaces.length);
  const ends = [...text.matchAll(/$/gm)].map(({ index }) => index);
  const picked = [pick(near), pick(ends), pick(starts), random(text.length + 1)];
  return picked.filter((place) => text.slice(0, place).isWellFormed());
}

function stateWith(name, doc, selection) {
  const extensions = [getLanguageForFile(name), indentOnInput()];
  const state = EditorState.create({ doc, selection, extensions });
  ensureSyntaxTree(state, doc.length, 60_000);
  // Only the next state has the tree as a whole.
  return state.update({}).state;
}

const change = (transaction) => {
  const changes = [];
  transaction.changes.iterChanges((from, to, _start, _end, added) => changes.push([from, to, added.toString()]));
  return [changes, transaction.newSelection.main.head];
};

/** The places and texts that a command changes, and where the caret is then. */
function done(command, state) {
  let did = null;
  command({ state, dispatch: (transaction) => (did = change(transaction)) });
  return did;
}

function record(name, text, place, head, word) {
  const state = stateWith(name, text, { anchor: place });
  const entered = done(insertNewlineAndIndent, state);
  const added = done(insertBlankLine, state);
  const indented = done(indentSelection, stateWith(name, text, { anchor: place, head }));
  const line = state.doc.lineAt(place).from;
  const at = line + /^[ \t]*/.exec(text.slice(line))[0].length;
  const [last, letter] = [at + word.length - 1, word.at(-1)];
  const almost = stateWith(name, text.slice(0, at) + word.slice(0, -1) + "\n" + text.slice(at), { anchor: last });
  const typed = almost.update({ ...almost.replaceSelection(letter), userEvent: "input.type" });
  const wrote = [almost.doc.toString(), last, letter, change(typed)];
  process.stdout.write(`${JSON.stringify([name, text, place, entered, added, [head, indented], wrote])}\n`);
}

for (const [ending, [words, more]] of Object.entries(LANGUAGES)) {
  const name = `sample.${ending}`;
  const code = readFileSync(join(SAMPLES, name), "utf8");
  for (let count = 0; count < CASES; count += 1) {
    const text = part(count % 2 ? code : more);
    for (const place of places(text)) {
      const head = pick([text.length, pick(places(text))]);
      record(name, text, place, head, pick(words));
    }
  }
}

// So much is not looked at again for each line.
for (const ending of ["dart", "r", "rb", "swift"]) {
  const [name, lines] = [`sample.${ending}`, LANGUAGES[ending][1]];
  const times = Math.ceil(24_000 / lines.length);
  const text = lines.repeat(times);
  const selected = stateWith(name, text, { anchor: 0, head: text.length });
  const { doc } = selected.update({ changes: done(indentSelection, selected)[0].map(([from, to, insert]) => ({ from, to, insert })) }).state;
  process.stdout.write(`${JSON.stringify([name, lines, times, doc.toString().split("\n").map((line) => /^ */.exec(line)[0].length)])}\n`);
}
