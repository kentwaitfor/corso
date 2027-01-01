//! R, after CodeMirror's `r` mode.

use crate::stream::{Kind, Line, Mode, UNIT, closing, is_word, regex, words};

pub struct R {
    string: Option<char>,
    /// The first one is around everything.
    blocks: Vec<Block>,
    /// How far this line is indented, or the one of the last block that ended.
    indented: isize,
}

struct Block {
    around: Around,
    indented: isize,
    column: usize,
    /// Whether something comes after it in the same line. It is not known right after its start.
    has_more: Option<bool>,
    /// It is a word with something else than a brace after it, so it ends with the line.
    is_short: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Around {
    Everything,
    /// After a word like `if`.
    Word,
    Bracket(char),
}

/// What a token means for the blocks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Sign(char),
    Word,
}

impl Default for R {
    fn default() -> Self {
        Self {
            string: None,
            blocks: vec![Block {
                around: Around::Everything,
                indented: -UNIT,
                column: 0,
                has_more: Some(false),
                is_short: false,
            }],
            indented: 0,
        }
    }
}

fn is_operator(c: char) -> bool {
    "+-*/^<>=!&|~$:".contains(c)
}

impl Mode for R {
    fn token(&mut self, line: &mut Line) -> Option<Kind> {
        if line.is_at_start() {
            let block = self.last();
            block.has_more.get_or_insert(false);
            if block.is_short {
                self.pop();
            }
            self.indented = line.indentation().cast_signed();
        }
        if line.eat_space() {
            return None;
        }
        let mut mark = None;
        let kind = match self.string {
            Some(quote) => self.string(line, quote),
            None => self.code(line, &mut mark),
        };
        if kind == Some(Kind::Comment) {
            return kind;
        }
        self.last().has_more.get_or_insert(true);
        if matches!(mark, Some(Mark::Sign(';' | '{' | '}'))) && self.last().around == Around::Word {
            self.pop();
        }
        let around = self.last().around;
        let starts = match mark {
            Some(Mark::Word) => Some(Around::Word),
            Some(Mark::Sign(sign)) => closing(sign).map(Around::Bracket),
            None => None,
        };
        if let Some(around) = starts {
            self.blocks.push(Block {
                around,
                indented: self.indented,
                column: line.column(),
                has_more: None,
                is_short: false,
            });
        } else if matches!(mark, Some(Mark::Sign(sign)) if around == Around::Bracket(sign)) {
            self.pop();
        } else if around == Around::Word {
            self.last().is_short = true;
        }
        kind
    }

    fn indent(&self, after: &str) -> Option<isize> {
        if self.string.is_some() {
            return Some(0);
        }
        let last = self.blocks.last()?;
        let closes = matches!(last.around, Around::Bracket(end) if after.starts_with(end));
        let outer = self.blocks.iter().nth_back(1);
        let block = outer.filter(|_| last.is_short).unwrap_or(last);
        let stays = match block.around {
            Around::Word => after.starts_with('{'),
            _ if block.has_more == Some(true) => {
                return Some(block.column.cast_signed() + isize::from(!closes));
            }
            _ => closes,
        };
        Some(block.indented + if stays { 0 } else { UNIT })
    }
}

impl R {
    fn last(&mut self) -> &mut Block {
        self.blocks.last_mut().expect("the first one stays")
    }

    fn pop(&mut self) {
        if self.blocks.len() > 1
            && let Some(block) = self.blocks.pop()
        {
            self.indented = block.indented;
        }
    }

    fn code(&mut self, line: &mut Line, mark: &mut Option<Mark>) -> Option<Kind> {
        let c = line.next()?;
        match c {
            '#' => {
                line.skip_to_end();
                Some(Kind::Comment)
            }
            '0' if line.eat('x') => {
                line.eat_while(|c| c.is_ascii_hexdigit());
                Some(Kind::Number)
            }
            '.' if line.eat_pattern(regex!(r"\d\d*(?:e[+\-]?\d+)?")) => Some(Kind::Number),
            '0'..='9' => {
                line.eat_pattern(regex!(r"\d*(?:\.\d+)?(?:e[+\-]\d+)?L?"));
                Some(Kind::Number)
            }
            quote @ ('\'' | '"') => {
                self.string = Some(quote);
                Some(Kind::String)
            }
            '`' => {
                line.eat_pattern(regex!("[^`]+`"));
                Some(Kind::SpecialString)
            }
            '.' if line.eat_pattern(regex!(r".(?:[.]|\d+)")) => Some(Kind::Keyword),
            'a'..='z' | 'A'..='Z' | '.' => {
                line.eat_while(|c| is_word(c) || c == '.');
                let word = line.current();
                let word = word.as_str();
                // The `else` of `else if` does not start a block of its own.
                if words!("if else repeat while function for").contains(word)
                    && !line.sees(regex!(r"^\s*if(\s+|$)"))
                {
                    *mark = Some(Mark::Word);
                }
                Some(
                    if words!(
                        "NULL NA Inf NaN NA_integer_ NA_real_ NA_complex_ NA_character_ TRUE FALSE"
                    )
                    .contains(word)
                    {
                        Kind::Atom
                    } else if words!("if else repeat while function for in next break")
                        .contains(word)
                    {
                        Kind::Keyword
                    } else if words!("list quote bquote eval return call parse deparse")
                        .contains(word)
                    {
                        Kind::Builtin
                    } else {
                        Kind::Variable
                    },
                )
            }
            '%' => {
                if line.skip_to('%') {
                    line.next();
                }
                Some(Kind::SpecialVariable)
            }
            '$' => Some(Kind::Operator),
            c if is_operator(c) => {
                line.eat_while(is_operator);
                Some(Kind::Operator)
            }
            '(' | ')' | '[' | ']' | '{' | '}' | ';' => {
                *mark = Some(Mark::Sign(c));
                (c == ';').then_some(Kind::Punctuation)
            }
            _ => None,
        }
    }

    fn string(&mut self, line: &mut Line, quote: char) -> Option<Kind> {
        if line.eat('\\') {
            match line.next() {
                Some('x') => {
                    line.eat_pattern(regex!(i "^[a-f0-9]{2}"));
                }
                Some(c @ ('u' | 'U')) => {
                    if line.eat('{') && line.skip_to('}') {
                        line.next();
                    } else if c == 'u' {
                        line.eat_pattern(regex!(i "^[a-f0-9]{4}"));
                    } else {
                        line.eat_pattern(regex!(i "^[a-f0-9]{8}"));
                    }
                }
                Some('0'..='7') => {
                    line.eat_pattern(regex!("^[0-7]{1,2}"));
                }
                _ => {}
            }
            return Some(Kind::SpecialString);
        }
        while let Some(c) = line.next() {
            if c == quote {
                self.string = None;
                break;
            }
            if c == '\\' {
                line.back_up(1);
                break;
            }
        }
        Some(Kind::String)
    }
}
