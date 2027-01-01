//! Indents lines in the languages that CodeMirror reads line by line, and compares them with it.
//! `compare/indenting-original.mjs` recorded what that does.

use std::sync::Arc;
use std::time::Duration;

use corso_content::source::Text;
use corso_content::source::buffer::{Buffer, Edit, Kind, Selection};
use corso_content::source::commands::{self, Broken, Width};
use corso_highlight::{Break, Language, Syntax};
use serde_json::{Value, json};

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// JavaScript counts in UTF-16.
fn place(text: &str, units: &Value) -> usize {
    let mut left = units.as_u64().unwrap();
    for (at, letter) in text.char_indices() {
        if left == 0 {
            return at;
        }
        left -= letter.len_utf16() as u64;
    }
    text.len()
}

/// The text and the caret after what the original changed, or as they were.
fn changed(text: &str, caret: &Value, change: &Value) -> Value {
    let Some(changes) = change[0].as_array() else {
        return json!([text, caret]);
    };
    let mut after = text.to_owned();
    for change in changes.iter().rev() {
        let range = place(text, &change[0])..place(text, &change[1]);
        after.replace_range(range, change[2].as_str().unwrap());
    }
    json!([after, change[1]])
}

struct Editor {
    buffer: Buffer,
    syntax: Syntax,
}

impl Editor {
    fn new(file: &str, text: &str, selection: Selection) -> Self {
        let mut buffer = Buffer::new(Arc::new(Text::new(text.into())));
        buffer.select(selection);
        let syntax = Syntax::read_unless(text, Language::of_file(file), || false);
        Self {
            buffer,
            syntax: syntax.expect("nobody cancels it"),
        }
    }

    fn indent(&self, place: usize, breaks: Break) -> Option<Width> {
        let mut indenter = self.syntax.indenter().expect("its lines have rules");
        indenter.columns(place, breaks).map(Width::Columns)
    }

    fn after(mut self, edit: impl Into<Option<Edit>>) -> Value {
        if let Some(edit) = edit.into() {
            self.buffer.edit(edit, Duration::ZERO);
        }
        let text = self.buffer.text().whole();
        json!([text, units(&text[..self.buffer.selection().head])])
    }

    fn break_line(self) -> Value {
        let (text, selection) = (self.buffer.text().clone(), self.buffer.selection());
        let between = self.syntax.between_brackets(selection.head);
        let breaks = match between {
            Some(_) => Break::Two,
            None => Break::One,
        };
        let indent = self.indent(selection.head, breaks);
        self.after(commands::break_line(
            &text,
            selection,
            Broken { indent, between },
        ))
    }

    fn add_line(self) -> Value {
        let (text, selection) = (self.buffer.text().clone(), self.buffer.selection());
        let indent = self.indent(commands::below(&text, selection), Break::One);
        self.after(commands::add_line(&text, selection, indent))
    }

    fn indent_lines(self) -> Value {
        let (text, selection) = (self.buffer.text().clone(), self.buffer.selection());
        let mut indenter = self.syntax.indenter().expect("its lines have rules");
        let edit = commands::indent_lines(&text, selection, |place| {
            indenter.columns(place, Break::None).map(Width::Columns)
        });
        drop(indenter);
        self.after(edit)
    }
}

fn written(file: &str, case: &Value) -> Value {
    let (text, letter) = (case[0].as_str().unwrap(), case[2].as_str().unwrap());
    let caret = place(text, &case[1]);
    let mut buffer = Buffer::new(Arc::new(Text::new(text.into())));
    buffer.select(Selection::at(caret));
    buffer.write(None, letter, Kind::Typing, Duration::ZERO);
    let (text, selection) = (buffer.text().clone(), buffer.selection());
    let editor = Editor::new(file, text.whole(), selection);
    let line = text.range(text.line_at(caret)).start;
    let before = &text.whole()[line..selection.head];
    let indent = Language::of_file(file)
        .filter(|language| language.indents_anew(before))
        .and_then(|_| editor.indent(line, Break::None));
    let edit = indent.and_then(|indent| commands::indent_anew(&text, selection, indent));
    editor.after(edit)
}

#[test]
fn lines_are_indented_as_in_the_original() {
    let mut wrong = vec![];
    for line in include_str!("original-indenting.jsonl").lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let (file, text) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
        let mut differs = |what: &str, own: Value, original: Value| {
            if own != original {
                let place = &case[2];
                wrong.push(format!(
                    "{what} in {file} at {place}:\n{text}\nnot {own}\nbut {original}"
                ));
            }
        };
        if case[3].is_array() && case[4].is_null() {
            let text = text.repeat(times(&case[2]));
            let all = Selection {
                anchor: 0,
                head: text.len(),
            };
            let own = Editor::new(file, &text, all).indent_lines();
            let lines = own[0].as_str().unwrap().split('\n');
            let own = lines.map(|line| line.len() - line.trim_start_matches(' ').len());
            differs("much", json!(own.collect::<Vec<_>>()), case[3].clone());
            continue;
        }
        let caret = place(text, &case[2]);
        let editor = |selection| Editor::new(file, text, selection);
        let at = Selection::at(caret);
        let original = |change| changed(text, &case[2], change);
        differs("broken", editor(at).break_line(), original(&case[3]));
        differs("added", editor(at).add_line(), original(&case[4]));
        let selected = Selection {
            anchor: caret,
            head: place(text, &case[5][0]),
        };
        let indented = changed(text, &case[5][0], &case[5][1]);
        differs("indented", editor(selected).indent_lines(), indented);
        let typed = &case[6];
        let original = changed(typed[0].as_str().unwrap(), &typed[1], &typed[3]);
        differs("typed", written(file, typed), original);
    }
    wrong.sort_by_key(String::len);
    let shown = wrong.iter().take(8).cloned().collect::<Vec<_>>();
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), shown.join("\n\n"));
}

fn times(count: &Value) -> usize {
    count.as_u64().unwrap().try_into().unwrap()
}
