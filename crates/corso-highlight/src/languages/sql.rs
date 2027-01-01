//! SQL, after the standard one of CodeMirror's `sql` mode.

use crate::stream::{Kind, Line, Mode, UNIT, is_word, regex, words};

#[derive(Default)]
pub struct Sql {
    state: State,
    brackets: Vec<Bracket>,
}

struct Bracket {
    end: &'static str,
    /// How far its line is indented.
    indented: usize,
    column: usize,
    /// Whether something comes after it in the same line. It is not known right after the bracket.
    has_more: Option<bool>,
}

#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Code,
    Quoted(char),
    /// With the number of open comments.
    Comment(usize),
}

fn is_operator(c: char) -> bool {
    "*+-%<>!=&|~^/".contains(c)
}

fn is_punctuation(c: char) -> bool {
    matches!(c, ';' | '.' | ',' | ':')
}

impl Mode for Sql {
    fn token(&mut self, line: &mut Line) -> Option<Kind> {
        if line.is_at_start()
            && let Some(bracket) = self.brackets.last_mut()
        {
            bracket.has_more.get_or_insert(false);
        }
        let kind = match self.state {
            State::Code if line.eat_space() => return None,
            State::Code => self.code(line),
            State::Quoted(quote) => self.quoted(line, quote),
            State::Comment(depth) => self.comment(line, depth),
        };
        if kind == Some(Kind::Comment) {
            return kind;
        }
        if let Some(bracket) = self.brackets.last_mut() {
            bracket.has_more.get_or_insert(true);
        }
        let token = line.current();
        let end = match &*token {
            "(" => ")",
            "[" => "]",
            _ => {
                self.brackets.pop_if(|bracket| bracket.end == token);
                return kind;
            }
        };
        self.brackets.push(Bracket {
            end,
            indented: line.indentation(),
            column: line.column(),
            has_more: None,
        });
        kind
    }

    fn indent(&self, after: &str) -> Option<isize> {
        let bracket = self.brackets.last()?;
        let (base, step) = match bracket.has_more {
            Some(true) => (bracket.column, 1),
            _ => (bracket.indented, UNIT),
        };
        let closes = after.starts_with(bracket.end);
        Some(base.cast_signed() + if closes { 0 } else { step })
    }
}

impl Sql {
    fn code(&mut self, line: &mut Line) -> Option<Kind> {
        let c = line.next()?;
        match c {
            '0' if line.eat_pattern(regex!("^[xX][0-9a-fA-F]+"))
                || line.eat_pattern(regex!("^b[01]*")) =>
            {
                return Some(Kind::Number);
            }
            'x' | 'X' if line.eat_pattern(regex!("^'[0-9a-fA-F]*'")) => return Some(Kind::Number),
            'b' | 'B' if line.eat_pattern(regex!("^'[01]+'")) => return Some(Kind::Number),
            '0'..='9' => {
                line.eat_pattern(regex!(r"^[0-9]*(\.[0-9]+)?([eE][-+]?[0-9]+)?"));
                return Some(Kind::Number);
            }
            '?' if line.eat_space() || line.is_at_end() || line.eat(';') => {
                return Some(Kind::MacroName);
            }
            '\'' | '"' => return self.quoted(line, c),
            '-' if line.eat('-') => {
                line.skip_to_end();
                return Some(Kind::Comment);
            }
            '/' if line.eat('*') => return self.comment(line, 1),
            '.' => {
                if line.eat_while(|c| c == '.') {
                    return None;
                }
                let is_table = line.eat_while(|c| is_word(c) || matches!(c, '$' | '#'));
                return is_table.then_some(Kind::Type);
            }
            '{' | '}' | '(' | ')' | '[' | ']' => return Some(Kind::Bracket),
            c if is_operator(c) => {
                line.eat_while(is_operator);
                return Some(Kind::Operator);
            }
            c if is_punctuation(c) => {
                line.eat_while(is_punctuation);
                return Some(Kind::Punctuation);
            }
            _ => {}
        }
        line.eat_while(is_word);
        let word = line.current().to_lowercase();
        let word = word.as_str();
        if matches!(word, "date" | "time" | "timestamp")
            && (line.eat_pattern(regex!("^( )+'[^']*'"))
                || line.eat_pattern(regex!("^( )+\"[^\"]*\"")))
        {
            return Some(Kind::Number);
        }
        if matches!(word, "false" | "true" | "null" | "unknown") {
            Some(Kind::Atom)
        } else if words!("bool boolean bit blob enum long longblob longtext medium mediumblob mediumint mediumtext \
            time timestamp tinyblob tinyint tinytext text bigint int int1 int2 int3 int4 int8 \
            integer float float4 float8 double char varbinary varchar varcharacter precision real \
            date datetime year unsigned signed decimal numeric").contains(word) {
            Some(Kind::Type)
        } else if words!("alter and as asc between by count create delete desc distinct drop from group having in \
            insert into is join like not on or order select set table union update values where \
            limit begin").contains(word) {
            Some(Kind::Keyword)
        } else {
            None
        }
    }

    fn quoted(&mut self, line: &mut Line, quote: char) -> Option<Kind> {
        self.state = State::Quoted(quote);
        let mut is_escaped = false;
        while let Some(c) = line.next() {
            if c == quote && !is_escaped {
                self.state = State::Code;
                break;
            }
            is_escaped = !is_escaped && c == '\\';
        }
        Some(Kind::String)
    }

    fn comment(&mut self, line: &mut Line, depth: usize) -> Option<Kind> {
        let depth = match line.eat_groups(regex!(r"^.*?(\/\*|\*\/)")) {
            None => {
                line.skip_to_end();
                depth
            }
            Some([Some(mark)]) if mark == "/*" => depth + 1,
            Some(_) => depth - 1,
        };
        self.state = if depth == 0 {
            State::Code
        } else {
            State::Comment(depth)
        };
        Some(Kind::Comment)
    }
}
