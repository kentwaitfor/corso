use super::UNIT;

/// The brackets and statements around a place, for the languages that look like C.
pub struct Blocks {
    /// The first one is around everything.
    open: Vec<Block>,
    /// How far this line is indented, or the one of the last bracket that closed.
    pub indented: isize,
}

pub struct Block {
    pub around: Around,
    pub indented: isize,
    pub column: usize,
    /// Whether something comes after it in the same line. It is not known right after a bracket.
    pub has_more: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Around {
    Everything,
    Statement {
        is_switch: bool,
    },
    /// Up to this bracket.
    Bracket(char),
}

impl Around {
    pub const fn is_statement(self) -> bool {
        matches!(self, Self::Statement { .. })
    }
}

impl Default for Blocks {
    fn default() -> Self {
        Self {
            open: vec![Block {
                around: Around::Everything,
                indented: -UNIT,
                column: 0,
                has_more: Some(false),
            }],
            indented: 0,
        }
    }
}

impl Blocks {
    pub fn last(&self) -> &Block {
        self.open.last().expect("the first one stays")
    }

    pub fn last_mut(&mut self) -> &mut Block {
        self.open.last_mut().expect("the first one stays")
    }

    pub fn around(&self) -> Around {
        self.last().around
    }

    /// The one around the last one.
    pub fn outer(&self) -> Option<&Block> {
        self.open.iter().nth_back(1)
    }

    /// The ones from the last one on outwards.
    pub fn outwards(&self) -> impl Iterator<Item = &Block> {
        self.open.iter().rev()
    }

    pub fn push(&mut self, around: Around, indented: isize, column: usize) {
        self.open.push(Block {
            around,
            indented,
            column,
            has_more: None,
        });
    }

    pub fn pop(&mut self) {
        if self.open.len() == 1 {
            return;
        }
        if let Some(block) = self.open.pop()
            && let Around::Bracket(_) = block.around
        {
            self.indented = block.indented;
        }
    }

    pub fn pop_statements(&mut self) {
        while self.around().is_statement() {
            self.pop();
        }
    }

    /// At a closing brace.
    pub fn close_brace(&mut self) {
        self.pop_statements();
        if self.around() == Around::Bracket('}') {
            self.pop();
        }
        self.pop_statements();
    }
}

/// What closes after this, if it is an opening bracket.
pub const fn closing(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}
