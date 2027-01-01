//! What some languages say about indenting. The others only know their brackets.

use super::{clike, groovy, lua, r, ruby, sql, swift};
use crate::Language;
use crate::stream::indenting::{Indent, Indenter};

pub enum Rule {
    /// A step more than the line where it starts, but not a line that starts like this.
    Continued { except: fn(&str) -> bool },
    /// What is between brackets.
    Delimited {
        closing: &'static str,
        /// Lines are below what comes after the opening bracket.
        aligns: bool,
    },
}

pub fn rule(language: Language, kind: &str) -> Option<Rule> {
    let delimited = |closing, aligns| Some(Rule::Delimited { closing, aligns });
    match (language, kind) {
        (Language::Nix, "Parenthesized") => delimited(")", true),
        (Language::Nix, "AttrSet") => delimited("}", true),
        (Language::Nix, "List") => delimited("]", true),
        (Language::Nix, "Let") => Some(Rule::Continued {
            except: |line| starts_with_word(line, "in"),
        }),
        (Language::CSharp, "Delim") => Some(Rule::Continued {
            except: |line| {
                starts_with_word(line, "case") || without_indent(line).starts_with("default:")
            },
        }),
        (Language::Hcl, "Block") => delimited("}", false),
        _ => None,
    }
}

/// What indents lines in a language that is read line by line, if it says something about it.
pub fn by_line(language: Language, code: &[u16]) -> Option<Box<dyn Indent + '_>> {
    Some(match language {
        Language::Dart => Box::new(Indenter::<clike::Clike<clike::Dart>>::new(code)),
        Language::Groovy => Box::new(Indenter::<groovy::Groovy>::new(code)),
        Language::Kotlin => Box::new(Indenter::<clike::Clike<clike::Kotlin>>::new(code)),
        Language::Lua => Box::new(Indenter::<lua::Lua>::new(code)),
        Language::R => Box::new(Indenter::<r::R>::new(code)),
        Language::Ruby => Box::new(Indenter::<ruby::Ruby>::new(code)),
        Language::Scala => Box::new(Indenter::<clike::Clike<clike::Scala>>::new(code)),
        Language::Sql => Box::new(Indenter::<sql::Sql>::new(code)),
        Language::Swift => Box::new(Indenter::<swift::Swift>::new(code)),
        _ => return None,
    })
}

/// Whether a line is indented anew, as soon as this is written before the caret.
pub fn is_indented_anew(language: Language, before: &str) -> bool {
    let line = without_indent(before);
    match language {
        Language::Nix => ["in", "}", ")", "]"].contains(&line),
        Language::CSharp => {
            let words = ["else", "catch", "finally", "case"];
            [")", "]", "}"].contains(&line)
                || line.starts_with("default:")
                || words.iter().any(|word| starts_with_word(line, word))
        }
        Language::Dart | Language::Kotlin => {
            let is_case = line
                .strip_prefix("case ")
                .is_some_and(|case| case.ends_with(':'));
            is_case || ["default:", "{", "{}", "}"].contains(&line)
        }
        Language::Groovy | Language::Scala => ["{", "}"].contains(&line),
        Language::Lua => ["end", "until", "else", ")", "}"].contains(&line),
        Language::Ruby => ["end", "rescue", "elsif", "else", "}"].contains(&line),
        Language::Swift => [")", "}", "]"].contains(&line),
        _ => false,
    }
}

fn without_indent(line: &str) -> &str {
    line.trim_start_matches(crate::syntax::is_space)
}

fn starts_with_word(line: &str, word: &str) -> bool {
    let rest = without_indent(line).strip_prefix(word);
    let is_word = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
    rest.is_some_and(|rest| !rest.starts_with(is_word))
}
