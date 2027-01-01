//! Scala, Kotlin and Dart, after CodeMirror's `clike` mode.

use std::collections::HashSet;
use std::marker::PhantomData;

use crate::stream::{
    Around, Blocks, Kind, Line, Mode, Pattern, UNIT, closing, is_digit, is_word, regex, words,
};

pub struct Clike<F> {
    state: State,
    last: Last,
    blocks: Blocks,
    /// The strings around the current code, for Dart.
    around: Vec<DartString>,
    family: PhantomData<F>,
}

impl<F> Default for Clike<F> {
    fn default() -> Self {
        Self {
            state: State::Code,
            last: Last::Other,
            blocks: Blocks::default(),
            around: Vec::new(),
            family: PhantomData,
        }
    }
}

#[derive(Clone, Copy)]
enum State {
    Code,
    /// With the number of open comments.
    Comment(usize),
    Quoted(char),
    /// In three quotes, for Scala.
    Triple,
    Kotlin {
        is_triple: bool,
    },
    Dart(DartString),
    /// At the `$` in a string, for Dart.
    Dollar,
    /// A name after it.
    Name,
}

#[derive(Clone, Copy)]
struct DartString {
    quote: char,
    is_triple: bool,
    is_raw: bool,
}

/// The last token, if it matters.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    /// A name after it is a definition.
    Definition,
    Dot,
    /// A closing brace or parenthesis.
    Closing,
    Operator,
    Variable,
    Other,
}

/// One of the languages.
pub trait Family: Sized {
    fn keywords() -> &'static HashSet<&'static str>;
    fn types() -> &'static HashSet<&'static str>;
    /// The keywords before a definition.
    fn defining() -> &'static HashSet<&'static str>;
    fn builtins() -> &'static HashSet<&'static str>;
    fn atoms() -> &'static HashSet<&'static str>;
    fn number() -> &'static Pattern;

    fn is_operator(c: char) -> bool {
        "+-*&%=<>!?|/".contains(c)
    }

    /// The keywords that start a statement in another one. Without any, statements are not indented.
    fn statements() -> Option<&'static HashSet<&'static str>> {
        None
    }

    /// How far a line is indented, if the language has a way of its own for it.
    fn indent(_mode: &Clike<Self>, _after: &str) -> Option<isize> {
        None
    }

    /// What a name is, if nothing else is known about it.
    fn name(_: &str) -> Kind {
        Kind::Variable
    }

    /// Reads a token that starts with `c`, if the language has a way of its own for it.
    fn special(mode: &mut Clike<Self>, line: &mut Line, c: char) -> Option<Option<Kind>>;
}

fn is_name(c: char) -> bool {
    is_word(c) || c == '$' || c >= '\u{a1}'
}

fn annotation(line: &mut Line, has_dots: bool) -> Option<Kind> {
    line.eat_while(|c| is_word(c) || c == '$' || has_dots && c == '.');
    Some(Kind::Meta)
}

/// What a token means for the brackets and the next one.
#[derive(Default)]
struct Found {
    mark: Option<char>,
    is_defining: bool,
    starts_statement: bool,
}

impl<F: Family> Mode for Clike<F> {
    fn token(&mut self, line: &mut Line) -> Option<Kind> {
        if line.is_at_start() {
            self.blocks.last_mut().has_more.get_or_insert(false);
            self.blocks.indented = line.indentation().cast_signed();
        }
        if line.eat_space() {
            return None;
        }
        let is_known = self.blocks.last().has_more.is_some();
        let mut found = Found::default();
        let mut kind = match self.state {
            State::Code => self.code(line, &mut found),
            _ => self.go_on(line),
        };
        if matches!(kind, Some(Kind::Comment | Kind::Meta)) {
            return kind;
        }
        if !is_known {
            self.blocks.last_mut().has_more = Some(true);
        }
        self.follow(line, &found);
        if kind == Some(Kind::Variable) {
            kind = Some(match self.last {
                Last::Definition => Kind::Definition,
                _ => F::name(&line.current()),
            });
        }
        self.last = match (kind, found.mark) {
            _ if found.is_defining => Last::Definition,
            (Some(Kind::Definition), _) => Last::Definition,
            (Some(Kind::Operator), _) => Last::Operator,
            (Some(Kind::Variable), _) => Last::Variable,
            (None, Some('.')) => Last::Dot,
            (None, Some('}' | ')')) => Last::Closing,
            _ => Last::Other,
        };
        kind
    }

    fn indent(&self, after: &str) -> Option<isize> {
        if !matches!(self.state, State::Code) {
            return None;
        }
        if let Some(indented) = F::indent(self, after) {
            return Some(indented);
        }
        let last = self.blocks.last();
        let closes = matches!(last.around, Around::Bracket(end) if after.starts_with(end));
        let skips = last.around.is_statement() && after.starts_with('}');
        let mut outwards = self.blocks.outwards().skip(usize::from(skips));
        let block = outwards.next()?;
        if block.around.is_statement() {
            return Some(block.indented + if after.starts_with('{') { 0 } else { UNIT });
        }
        if block.has_more == Some(true) {
            return Some(block.column.cast_signed() + isize::from(!closes));
        }
        if closes {
            return Some(block.indented);
        }
        let is_switch = outwards
            .next()
            .is_some_and(|outer| outer.around == Around::Statement { is_switch: true });
        let is_case = ["case", "default"].iter().any(|word| {
            let rest = after.strip_prefix(word);
            rest.is_some_and(|rest| !rest.starts_with(is_word))
        });
        let is_in_case = is_switch && !is_case && block.around != Around::Bracket(')');
        Some(block.indented + UNIT + if is_in_case { UNIT } else { 0 })
    }
}

impl<F: Family> Clike<F> {
    /// Goes in and out of blocks.
    fn follow(&mut self, line: &Line, found: &Found) {
        let blocks = &mut self.blocks;
        let around = blocks.around();
        let ends = match found.mark {
            Some(';' | ':') => true,
            Some(',') => line.sees(regex!(r"^\s*(?:\/\/.*)?$")),
            _ => false,
        };
        if ends {
            blocks.pop_statements();
        } else if let Some(end) = found.mark.and_then(closing) {
            let last = blocks.last();
            let indented = if around.is_statement() {
                last.indented
            } else {
                blocks.indented
            };
            blocks.push(Around::Bracket(end), indented, line.column());
        } else if found.mark == Some('}') {
            blocks.close_brace();
        } else if found
            .mark
            .is_some_and(|mark| around == Around::Bracket(mark))
        {
            blocks.pop();
        } else if F::statements().is_some()
            && (matches!(around, Around::Everything | Around::Bracket('}'))
                || around.is_statement() && found.starts_statement)
        {
            let indented = blocks.indented;
            let is_switch = line.current() == "switch";
            blocks.push(Around::Statement { is_switch }, indented, line.column());
        }
    }

    fn code(&mut self, line: &mut Line, found: &mut Found) -> Option<Kind> {
        let c = line.next()?;
        if let Some(kind) = F::special(self, line, c) {
            return kind;
        }
        if matches!(c, '"' | '\'') {
            self.state = State::Quoted(c);
            return self.go_on(line);
        }
        if is_digit(c) || c == '.' {
            line.back_up(1);
            if line.eat_pattern(F::number()) {
                return Some(Kind::Number);
            }
            line.next();
        }
        if "[]{}(),;:.".contains(c) {
            found.mark = Some(c);
            return None;
        }
        if c == '/' && line.eat('/') {
            line.skip_to_end();
            return Some(Kind::Comment);
        }
        if F::is_operator(c) {
            while !line.sees(regex!(r"^\/[\/*]")) && line.eat_if(F::is_operator).is_some() {}
            return Some(Kind::Operator);
        }
        line.eat_while(is_name);
        let word = line.current();
        let word = word.as_str();
        found.starts_statement = F::statements().is_some_and(|words| words.contains(word));
        Some(if F::keywords().contains(word) {
            found.is_defining = F::defining().contains(word);
            Kind::Keyword
        } else if F::types().contains(word) {
            Kind::Type
        } else if F::builtins().contains(word) {
            Kind::Builtin
        } else if F::atoms().contains(word) {
            Kind::Atom
        } else {
            Kind::Variable
        })
    }

    /// Reads on in something that is not code.
    fn go_on(&mut self, line: &mut Line) -> Option<Kind> {
        match self.state {
            State::Code => return self.code(line, &mut Found::default()),
            State::Comment(depth) => {
                self.comment(line, depth);
                return Some(Kind::Comment);
            }
            State::Quoted(quote) => {
                let mut is_escaped = false;
                while let Some(c) = line.next() {
                    if c == quote && !is_escaped {
                        self.state = State::Code;
                        break;
                    }
                    is_escaped = !is_escaped && c == '\\';
                }
            }
            State::Triple => {
                let mut is_escaped = false;
                while !line.is_at_end() {
                    if !is_escaped && line.eat_text("\"\"\"") {
                        self.state = State::Code;
                        break;
                    }
                    is_escaped = line.next() == Some('\\') && !is_escaped;
                }
            }
            State::Kotlin { is_triple } => self.kotlin_string(line, is_triple),
            State::Dart(string) => self.dart_string(line, string),
            State::Dollar => {
                line.eat('$');
                let is_code = line.eat('{');
                self.state = if is_code { State::Code } else { State::Name };
                return None;
            }
            State::Name => {
                line.eat_while(is_word);
                self.leave();
                return Some(Kind::Variable);
            }
        }
        Some(Kind::String)
    }

    fn comment(&mut self, line: &mut Line, mut depth: usize) {
        while let Some(c) = line.next() {
            if c == '*' && line.eat('/') {
                depth -= 1;
                if depth == 0 {
                    self.state = State::Code;
                    return;
                }
            } else if c == '/' && line.eat('*') {
                depth += 1;
            }
        }
        self.state = State::Comment(depth);
    }

    /// Starts a comment, if there is one after a slash.
    fn start_comment(&mut self, line: &mut Line, c: char) -> Option<Option<Kind>> {
        (c == '/' && line.eat('*')).then(|| {
            self.state = State::Comment(1);
            self.go_on(line)
        })
    }

    fn kotlin_string(&mut self, line: &mut Line, is_triple: bool) {
        let mut is_escaped = false;
        if !is_triple {
            // It always ends with its line.
            self.state = State::Code;
        }
        while !line.is_at_end() {
            if is_triple && line.eat_text("\"\"\"") {
                self.state = State::Code;
                break;
            }
            if !is_triple && !is_escaped && line.eat('"') {
                break;
            }
            let c = line.next();
            if !is_escaped && c == Some('$') && line.eat('{') {
                line.skip_to('}');
            }
            is_escaped = !is_escaped && c == Some('\\') && !is_triple;
        }
    }

    fn start_dart_string(&mut self, line: &mut Line, quote: char, is_raw: bool) -> Option<Kind> {
        let mut is_triple = false;
        if line.eat(quote) {
            if !line.eat(quote) {
                return Some(Kind::String);
            }
            is_triple = true;
        }
        self.state = State::Dart(DartString {
            quote,
            is_triple,
            is_raw,
        });
        self.go_on(line)
    }

    fn dart_string(&mut self, line: &mut Line, string: DartString) {
        let DartString {
            quote,
            is_triple,
            is_raw,
        } = string;
        let mut is_escaped = false;
        while let Some(c) = line.peek() {
            if !is_raw && !is_escaped && c == '$' {
                self.around.push(string);
                self.state = State::Dollar;
                break;
            }
            line.next();
            let is_end = c == quote && !is_escaped;
            if is_end && (!is_triple || line.eat_text(&String::from_iter([quote, quote]))) {
                self.state = State::Code;
                break;
            }
            is_escaped = !is_raw && !is_escaped && c == '\\';
        }
    }

    /// Goes back to the string around this code. Returns whether there is one.
    fn leave(&mut self) -> bool {
        let around = self.around.pop();
        self.state = around.map_or(State::Code, State::Dart);
        around.is_some()
    }
}

pub struct Scala;

impl Family for Scala {
    fn keywords() -> &'static HashSet<&'static str> {
        words!(
            "abstract case catch class def do else extends final finally for forSome if implicit \
            import lazy match new null object override package private protected return sealed super \
            this throw trait try type val var while with yield _ assert assume require print println \
            printf readLine readBoolean readByte readShort readChar readInt readLong readFloat \
            readDouble"
        )
    }

    fn types() -> &'static HashSet<&'static str> {
        words!(
            "AnyVal App Application Array BufferedIterator BigDecimal BigInt Char Console Either \
            Enumeration Equiv Error Exception Fractional Function IndexedSeq Int Integral Iterable \
            Iterator List Map Numeric Nil NotNull Option Ordered Ordering PartialFunction \
            PartialOrdering Product Proxy Range Responder Seq Serializable Set Specializable Stream \
            StringBuilder StringContext Symbol Throwable Traversable TraversableOnce Tuple Unit \
            Vector Boolean Byte Character CharSequence Class ClassLoader Cloneable Comparable \
            Compiler Double Float Integer Long Math Number Object Package Pair Process Runtime \
            Runnable SecurityManager Short StackTraceElement StrictMath String StringBuffer System \
            Thread ThreadGroup ThreadLocal Triple Void"
        )
    }

    fn defining() -> &'static HashSet<&'static str> {
        words!("class enum def object package trait type val var")
    }

    fn builtins() -> &'static HashSet<&'static str> {
        words!("")
    }

    fn atoms() -> &'static HashSet<&'static str> {
        words!("true false null")
    }

    fn number() -> &'static Pattern {
        regex!(i r"^(?:0x[a-f\d]+|0b[01]+|(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?)(u|ll?|l|f)?")
    }

    fn is_operator(c: char) -> bool {
        "+-*&%=<>!?|/#:@".contains(c)
    }

    fn special(mode: &mut Clike<Self>, line: &mut Line, c: char) -> Option<Option<Kind>> {
        match c {
            '@' => Some(annotation(line, false)),
            '"' if line.eat_text("\"\"") => {
                mode.state = State::Triple;
                Some(mode.go_on(line))
            }
            '\'' => {
                if line.eat_pattern(regex!(r"^(\\[^'\s]+|[^\\'])'")) {
                    return Some(Some(Kind::Character));
                }
                line.eat_while(is_name);
                Some(Some(Kind::Atom))
            }
            '=' => {
                // The arrow of a function that starts in the line of its brace.
                let bracket = mode.blocks.last_mut();
                if bracket.around != Around::Bracket('}')
                    || bracket.has_more != Some(true)
                    || !line.eat('>')
                {
                    return None;
                }
                bracket.has_more = None;
                Some(Some(Kind::Operator))
            }
            _ => mode.start_comment(line, c),
        }
    }
}

pub struct Kotlin;

impl Family for Kotlin {
    fn keywords() -> &'static HashSet<&'static str> {
        words!(
            "package as typealias class interface this super val operator var fun for is in This \
            throw return annotation break continue object if else while do try when !in !is as? file \
            import where by get set abstract enum open inner override private public internal \
            protected catch finally out final vararg reified dynamic companion constructor init \
            sealed field property receiver param sparam lateinit data inline noinline tailrec \
            external crossinline const infix suspend actual expect setparam"
        )
    }

    fn types() -> &'static HashSet<&'static str> {
        words!(
            "Boolean Byte Character CharSequence Class ClassLoader Cloneable Comparable Compiler \
            Double Exception Float Integer Long Math Number Object Package Pair Process Runtime \
            Runnable SecurityManager Short StackTraceElement StrictMath String StringBuffer System \
            Thread ThreadGroup ThreadLocal Throwable Triple Void Annotation Any BooleanArray \
            ByteArray Char CharArray DeprecationLevel DoubleArray Enum FloatArray Function Int \
            IntArray Lazy LazyThreadSafetyMode LongArray Nothing ShortArray Unit"
        )
    }

    fn defining() -> &'static HashSet<&'static str> {
        words!("class val var object interface fun")
    }

    fn builtins() -> &'static HashSet<&'static str> {
        words!("")
    }

    fn atoms() -> &'static HashSet<&'static str> {
        words!("true false null this")
    }

    fn number() -> &'static Pattern {
        regex!(i concat!(
            r"^(?:0x[a-f\d_]+|0b[01_]+|(?:[\d_]+(\.\d+)?|\.\d+)(?:e[-+]?[\d_]+)?)",
            "(ul?|l|f)?",
        ))
    }

    fn indent(mode: &Clike<Self>, after: &str) -> Option<isize> {
        let (last, block) = (mode.last, mode.blocks.last());
        let is_block = block.around == Around::Bracket('}');
        if last == Last::Closing && after.is_empty() {
            return Some(mode.blocks.indented);
        }
        let goes_on = match last {
            Last::Operator => after != "}" && !is_block,
            Last::Variable | Last::Closing => after.starts_with('.'),
            _ => false,
        };
        if goes_on {
            return Some(block.indented + 2 * UNIT);
        }
        let step = if after.starts_with('}') { 0 } else { UNIT };
        (is_block && block.has_more == Some(true)).then_some(block.indented + step)
    }

    fn special(mode: &mut Clike<Self>, line: &mut Line, c: char) -> Option<Option<Kind>> {
        match c {
            '@' => Some(annotation(line, false)),
            '*' if mode.last == Last::Dot => Some(Some(Kind::Variable)),
            '*' => Some(Some(Kind::Operator)),
            '"' => {
                let is_triple = line.eat_text("\"\"");
                mode.state = State::Kotlin { is_triple };
                Some(mode.go_on(line))
            }
            _ => mode.start_comment(line, c),
        }
    }
}

pub struct Dart;

impl Family for Dart {
    fn keywords() -> &'static HashSet<&'static str> {
        words!(
            "this super static final const abstract class extends external factory implements mixin \
            get native set typedef with enum throw rethrow assert break case continue default in \
            return new deferred async await covariant try catch finally do else for if switch while \
            import library export part of show hide is as extension on yield late required sealed \
            base interface when inline"
        )
    }

    fn types() -> &'static HashSet<&'static str> {
        words!("")
    }

    fn defining() -> &'static HashSet<&'static str> {
        words!("")
    }

    fn builtins() -> &'static HashSet<&'static str> {
        words!("void bool num int double dynamic var String Null Never")
    }

    fn atoms() -> &'static HashSet<&'static str> {
        words!("true false null")
    }

    fn number() -> &'static Pattern {
        regex!(i r"^(?:0x[a-f\d_]+|(?:[\d_]+\.?[\d_]*|\.[\d_]+)(?:e[-+]?[\d_]+)?)")
    }

    fn statements() -> Option<&'static HashSet<&'static str>> {
        Some(words!("try catch finally do else for if switch while"))
    }

    fn special(mode: &mut Clike<Self>, line: &mut Line, c: char) -> Option<Option<Kind>> {
        match c {
            '@' => Some(annotation(line, true)),
            '\'' | '"' => Some(mode.start_dart_string(line, c, false)),
            'r' => {
                let quote = line.eat_if(|c| matches!(c, '\'' | '"'))?;
                Some(mode.start_dart_string(line, quote, true))
            }
            '}' if !mode.around.is_empty() => {
                mode.leave();
                Some(None)
            }
            _ => mode.start_comment(line, c),
        }
    }

    fn name(word: &str) -> Kind {
        // A name in upper case is most likely a class.
        let word = word.trim_start_matches(['_', '$']);
        let is_class = word.starts_with(|c: char| c.is_ascii_uppercase())
            && word.chars().all(|c| is_word(c) || c == '$');
        if is_class { Kind::Type } else { Kind::Variable }
    }
}
