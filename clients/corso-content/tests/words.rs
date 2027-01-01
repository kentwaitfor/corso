//! Goes over words, and deletes and selects them, in the languages that have signs in their words.
//! `compare/words-original.mjs` recorded what CodeMirror does.

use std::sync::Arc;
use std::time::Duration;

use corso_content::diff::Ruler;
use corso_content::source::buffer::{Buffer, Kind, Selection};
use corso_content::source::commands::{self, Direction};
use corso_content::source::{Document, Setting, Text, Words};
use corso_highlight::Language;
use serde_json::{Value, json};

use Direction::{Ahead, Back};

struct Even;

impl Ruler for Even {
    fn width(&self, text: &str) -> f64 {
        text.chars().count() as f64
    }
}

const SETTING: Setting = Setting {
    line_height: 20.,
    around: 0.,
    wrap: None,
};

/// The place in bytes of one in UTF-16, in which JavaScript counts.
fn place(text: &str, units: usize) -> usize {
    let mut counted = 0;
    let mut letters = text.char_indices();
    let found = letters.find(|(_, letter)| {
        let is_there = counted == units;
        counted += letter.len_utf16();
        is_there
    });
    found.map_or(text.len(), |(at, _)| at)
}

fn units(text: &str, at: usize) -> usize {
    text[..at].encode_utf16().count()
}

fn press(key: &str, text: &str, at: usize, words: Words) -> Value {
    // The text was written just now, because the words have to outlast a change.
    let mut buffer = Buffer::new(Arc::new(Text::new("".into())));
    buffer.set_words(words);
    buffer.write(None, text, Kind::Other, Duration::ZERO);
    buffer.select(Selection::at(at));
    let now = buffer.text().clone();
    let edit = match key {
        "left" => return json!(units(text, commands::beside_word(&now, at, Back))),
        "right" => return json!(units(text, commands::beside_word(&now, at, Ahead))),
        "click" => {
            let word = Document::new(now, SETTING, &Even).word(at);
            return json!([units(text, word.start), units(text, word.end)]);
        }
        "deleteLeft" => commands::word_to_delete(&now, at, Back),
        "deleteRight" => commands::word_to_delete(&now, at, Ahead),
        "word" => {
            buffer.select(commands::word(&now, at));
            at
        }
        other => panic!("no key is called {other}"),
    };
    if let Some(edit) = commands::delete(Selection::at(at), edit) {
        buffer.edit(edit, Duration::ZERO);
    }
    let (after, selection) = (buffer.text().whole(), buffer.selection());
    json!([
        after,
        units(after, selection.anchor),
        units(after, selection.head)
    ])
}

#[test]
fn words_have_the_signs_that_they_have_in_the_original() {
    let mut wrong = vec![];
    for line in include_str!("original-words.jsonl").lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let text = case[1].as_str().unwrap();
        let at = case[2].as_u64().unwrap() as usize;
        let language = Language::of_file(case[0].as_str().unwrap()).unwrap();
        let words = Words::with(language.signs_in_words());
        let seen = press(case[3].as_str().unwrap(), text, place(text, at), words);
        let expected = match &case[4] {
            Value::Null => json!([text, at, at]),
            after => after.clone(),
        };
        if seen != expected {
            wrong.push(format!("{line} not {seen}"));
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}
