//! Groovy, after CodeMirror's `groovy` mode.

use crate::stream::{
    Around, Blocks, Kind, Line, Mode, UNIT, closing, is_digit, is_word, regex, words,
};

pub struct Groovy {
    /// The parts of the code around the next token.
    inside: Vec<Inside>,
    /// Whether a value can come next, so that a slash starts a pattern.
    expects_value: bool,
    /// Whether the statement goes on in the next line.
    goes_on: bool,
    is_after_dot: bool,
    blocks: Blocks,
}

#[derive(Clone, Copy)]
enum Inside {
    /// Code in a string, with the number of open braces.
    Braces(usize),
    /// A name after a `$` in a string.
    Name,
    Comment,
    Quoted {
        quote: char,
        is_triple: bool,
    },
}

impl Default for Groovy {
    fn default() -> Self {
        Self {
            inside: Vec::new(),
            expects_value: true,
            goes_on: true,
            is_after_dot: false,
            blocks: Blocks::default(),
        }
    }
}

impl Mode for Groovy {
    fn token(&mut self, line: &mut Line) -> Option<Kind> {
        if line.is_at_start() {
            self.blocks.last_mut().has_more.get_or_insert(false);
            self.blocks.indented = line.indentation().cast_signed();
            if self.blocks.around().is_statement() && !self.goes_on {
                self.blocks.pop();
            }
        }
        if line.eat_space() {
            return None;
        }
        let mut mark = None;
        let kind = self.next(line, &mut mark);
        if kind == Some(Kind::Comment) {
            return kind;
        }
        self.blocks.last_mut().has_more.get_or_insert(true);
        self.follow(mark, line.column());
        self.expects_value = match mark {
            Some(Mark::Sign(sign)) => !matches!(sign, ')' | ']' | '}'),
            Some(_) => true,
            None => matches!(kind, None | Some(Kind::Operator | Kind::Keyword)),
        };
        self.goes_on = self.expects_value && mark != Some(Mark::Alone);
        self.is_after_dot = mark == Some(Mark::Sign('.'));
        kind
    }

    fn indent(&self, after: &str) -> Option<isize> {
        if !matches!(self.inside.last(), None | Some(Inside::Braces(_))) {
            return None;
        }
        let block = self.blocks.last();
        let ended = block.around.is_statement() && !self.goes_on;
        let block = self.blocks.outer().filter(|_| ended).unwrap_or(block);
        let closes = matches!(block.around, Around::Bracket(end) if after.starts_with(end));
        let stays = match block.around {
            Around::Statement { .. } => after.starts_with('{'),
            _ if block.has_more == Some(true) => {
                return Some(block.column.cast_signed() + isize::from(!closes));
            }
            _ => closes,
        };
        Some(block.indented + if stays { 0 } else { UNIT })
    }
}

/// What a token means for the next one and for the blocks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Sign(char),
    Arrow,
    Label,
    /// A word that starts a statement, also in another one.
    Statement,
    /// A word that can be a whole statement.
    Alone,
}

fn is_name(c: char) -> bool {
    is_word(c) || c == '$'
}

impl Groovy {
    /// Goes in and out of blocks.
    fn follow(&mut self, mark: Option<Mark>, column: usize) {
        let blocks = &mut self.blocks;
        let around = blocks.around();
        let sign = match mark {
            Some(Mark::Sign(sign)) => Some(sign),
            _ => None,
        };
        let outer = blocks.outer().map(|outer| outer.around);
        if around.is_statement() && matches!(sign, Some(';' | ':')) {
            blocks.pop();
        } else if around.is_statement()
            && mark == Some(Mark::Arrow)
            && outer == Some(Around::Bracket('}'))
        {
            blocks.pop();
            blocks.last_mut().has_more = Some(false);
        } else if let Some(end) = sign.and_then(closing) {
            blocks.push(Around::Bracket(end), blocks.indented, column);
        } else if sign == Some('}') {
            blocks.close_brace();
        } else if sign.is_some_and(|sign| around == Around::Bracket(sign)) {
            blocks.pop();
        } else if matches!(around, Around::Everything | Around::Bracket('}'))
            || around.is_statement() && mark == Some(Mark::Statement)
        {
            let statement = Around::Statement { is_switch: false };
            blocks.push(statement, blocks.indented, column);
        }
    }

    fn next(&mut self, line: &mut Line, mark: &mut Option<Mark>) -> Option<Kind> {
        match self.inside.last_mut() {
            None => self.code(line, mark),
            Some(Inside::Braces(depth)) => {
                match line.peek() {
                    Some('}') if *depth == 1 => {
                        self.inside.pop();
                        return self.next(line, mark);
                    }
                    Some('}') => *depth -= 1,
                    Some('{') => *depth += 1,
                    _ => {}
                }
                self.code(line, mark)
            }
            Some(Inside::Name) => {
                let is_dot = line.eat('.');
                let is_name = !is_dot && line.eat_while(is_name);
                let goes_on = if is_dot {
                    line.eat_if(self::is_name).is_some()
                } else {
                    is_name && line.eat('.')
                };
                if !goes_on {
                    self.inside.pop();
                }
                if !is_dot && !is_name {
                    return self.next(line, mark);
                }
                is_name.then_some(Kind::Variable)
            }
            Some(Inside::Comment) => self.comment(line),
            Some(Inside::Quoted { quote, is_triple }) => {
                let (quote, is_triple) = (*quote, *is_triple);
                self.quoted(line, quote, is_triple)
            }
        }
    }

    fn code(&mut self, line: &mut Line, mark: &mut Option<Mark>) -> Option<Kind> {
        let c = line.next()?;
        match c {
            '"' | '\'' => return self.string(line, c),
            '[' | ']' | '{' | '}' | '(' | ')' | ',' | ';' | ':' | '.' => {
                *mark = Some(Mark::Sign(c));
                return None;
            }
            c if is_digit(c) => {
                line.eat_while(|c| is_word(c) || c == '.');
                return Some(Kind::Number);
            }
            '/' => {
                if line.eat('*') {
                    self.inside.push(Inside::Comment);
                    return self.comment(line);
                }
                if line.eat('/') {
                    line.skip_to_end();
                    return Some(Kind::Comment);
                }
                if self.expects_value {
                    return self.string(line, c);
                }
            }
            '-' if line.eat('>') => {
                *mark = Some(Mark::Arrow);
                return None;
            }
            _ => {}
        }
        if "+-*&%=<>!?|/~".contains(c) {
            line.eat_while(|c| "+-*&%=<>|~".contains(c));
            return Some(Kind::Operator);
        }
        line.eat_while(is_name);
        if c == '@' {
            line.eat_while(|c| is_name(c) || c == '.');
            return Some(Kind::Meta);
        }
        if self.is_after_dot {
            return Some(Kind::Property);
        }
        if line.eat(':') {
            *mark = Some(Mark::Label);
            return Some(Kind::Property);
        }
        let word = line.current();
        Some(if words!("null true false this").contains(word.as_str()) {
            Kind::Atom
        } else if words!("abstract as assert boolean break byte case catch char class const continue def default \
            do double else enum extends final finally float for goto if implements import in \
            instanceof int interface long native new package private protected public return short \
            static strictfp super switch synchronized threadsafe throw throws trait transient try \
            void volatile while").contains(word.as_str()) {
            let starts = words!("catch class def do else enum finally for if interface switch trait try while");
            if starts.contains(word.as_str()) {
                *mark = Some(Mark::Statement);
            } else if matches!(word.as_str(), "return" | "break" | "continue") {
                *mark = Some(Mark::Alone);
            }
            Kind::Keyword
        } else {
            Kind::Variable
        })
    }

    fn string(&mut self, line: &mut Line, quote: char) -> Option<Kind> {
        let mut is_triple = false;
        if quote != '/' && line.eat(quote) {
            if !line.eat(quote) {
                return Some(Kind::String);
            }
            is_triple = true;
        }
        self.inside.push(Inside::Quoted { quote, is_triple });
        self.quoted(line, quote, is_triple)
    }

    fn quoted(&mut self, line: &mut Line, quote: char, is_triple: bool) -> Option<Kind> {
        let mut is_escaped = false;
        let mut ends = !is_triple;
        while let Some(c) = line.next() {
            if c == quote && !is_escaped {
                if !is_triple {
                    break;
                }
                if line.eat_text(&String::from_iter([quote, quote])) {
                    ends = true;
                    break;
                }
            }
            if quote == '"' && c == '$' && !is_escaped {
                let inner = if line.eat('{') {
                    Some(Inside::Braces(1))
                } else {
                    line.sees(regex!(r"^\w")).then_some(Inside::Name)
                };
                if let Some(inner) = inner {
                    self.inside.push(inner);
                    return Some(Kind::String);
                }
            }
            is_escaped = !is_escaped && c == '\\';
        }
        if ends {
            self.inside.pop();
        }
        Some(Kind::String)
    }

    fn comment(&mut self, line: &mut Line) -> Option<Kind> {
        if line.skip_past_comment() {
            self.inside.pop();
        }
        Some(Kind::Comment)
    }
}
