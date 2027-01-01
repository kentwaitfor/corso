//! Finds and replaces a text in an editor. The owner shows the bar for it.

use std::ops::Range;

use corso_content::source::Text;
use corso_content::source::buffer::{Selection, Side, Way};
use corso_content::source::search::{self, Look, Match, Query};
use corso_vim::Expression;
use gpui::{Bounds, Context, Keystroke, Pixels};

use super::keys::{Command, command};
use super::{Follows, Source, SourceEvent};
use crate::find_bar::Found;
use crate::shortcut::Keyboard;

/// More are not counted.
const MOST: usize = 10_000;
/// What is selected is looked for if it is not longer.
const LONGEST: usize = 100;

/// What is looked for. The bar looks for a text, and Vim's keys for an expression, which the bar then goes on with.
#[derive(Debug, Clone)]
pub(super) enum Sought {
    Text(Query),
    Expression(Expression),
}

impl Default for Sought {
    fn default() -> Self {
        Self::Text(Query::default())
    }
}

impl Sought {
    /// As the bar shows it.
    fn search(&self) -> &str {
        match self {
            Self::Text(query) => query.search(),
            Self::Expression(expression) => expression.source(),
        }
    }

    /// Whether there is something to look for, and it can be understood.
    fn is_valid(&self) -> bool {
        match self {
            Self::Text(query) => !query.is_empty(),
            Self::Expression(expression) => expression.can_be_read(),
        }
    }

    /// The same kind of search for what is selected. `None` if that does not fit in the bar.
    fn for_selected(&self, selected: &str) -> Option<Self> {
        if selected.is_empty() || selected.encode_utf16().count() > LONGEST {
            return None;
        }
        match self {
            Self::Text(_) if selected.contains('\n') => None,
            Self::Text(_) => Some(Self::Text(Query::new(selected, ""))),
            Self::Expression(own) => {
                let source = selected.replace('\n', "\\n");
                Some(Self::Expression(own.with_source(source)))
            }
        }
    }

    /// The matches in a part of the text. No two of them overlap.
    pub fn matches<'a>(
        &'a self,
        text: &'a Text,
        part: Range<usize>,
    ) -> Box<dyn Iterator<Item = Range<usize>> + 'a> {
        match self {
            Self::Text(query) => Box::new(query.matches(text, part).map(|found| found.range)),
            Self::Expression(own) => Box::new(own.matches(text.whole(), part)),
        }
    }
}

/// An expression finds no parts of letters.
const fn precise(range: Range<usize>) -> Match {
    Match {
        range,
        is_precise: true,
    }
}

impl Look for Sought {
    fn replacement(&self) -> &str {
        match self {
            Self::Text(query) => query.replacement(),
            // Writing one makes it a text.
            Self::Expression(_) => "",
        }
    }

    fn next(&self, text: &Text, after: Range<usize>) -> Option<Match> {
        match self {
            Self::Text(query) => query.next(text, after),
            Self::Expression(own) => own.next(text.whole(), after).map(precise),
        }
    }

    fn previous(&self, text: &Text, before: Range<usize>) -> Option<Match> {
        match self {
            Self::Text(query) => query.previous(text, before),
            Self::Expression(own) => own.previous(text.whole(), before).map(precise),
        }
    }

    fn all<'a>(&'a self, text: &'a Text) -> Box<dyn Iterator<Item = Match> + 'a> {
        match self {
            Self::Text(query) => query.all(text),
            Self::Expression(own) => {
                let all = own.matches(text.whole(), 0..text.whole().len());
                Box::new(all.map(precise))
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Finding {
    query: Sought,
    /// The bar is there, and matches are marked.
    is_open: bool,
    matches: Vec<Range<usize>>,
    has_more: bool,
    /// What the bar covers of the page.
    pub covered: Covered,
}

/// How much of a page something lies over, at its top and at its bottom.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Covered {
    pub top: f64,
    pub bottom: f64,
}

/// Where a match is in the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chosen {
    pub top: f64,
    pub bottom: f64,
    pub right: f64,
}

impl Finding {
    pub const fn is_open(&self) -> bool {
        self.is_open
    }

    /// What is marked in the text.
    pub fn marked(&self) -> Option<&Sought> {
        (self.is_open && self.query.is_valid()).then_some(&self.query)
    }

    /// After the text has changed, or what is looked for.
    pub fn count(&mut self, text: &Text) {
        if !self.is_open {
            return;
        }
        let mut found = self.query.matches(text, 0..text.whole().len());
        self.matches = found.by_ref().take(MOST).collect();
        self.has_more = found.next().is_some();
    }
}

impl Source {
    /// Marks what is looked for from now on. That is what is selected, or else the same as before.
    pub fn open_finding(&mut self, cx: &mut Context<Self>) {
        if self.finding.is_open {
            return;
        }
        self.finding.is_open = true;
        let selected = &self.text()[self.buffer.selection().range()];
        if let Some(query) = self.finding.query.for_selected(selected) {
            self.finding.query = query;
            self.keys.hide_matches();
        }
        self.recount(cx);
    }

    /// What was looked for is kept for the next time.
    pub fn close_finding(&mut self, cx: &mut Context<Self>) {
        self.finding.is_open = false;
        self.finding.covered = Covered::default();
        self.finding.matches.clear();
        cx.notify();
    }

    /// Vim's keys look for something, and so do the bar and its keys from now on.
    pub(super) fn look_for_expression(&mut self, own: Expression, cx: &mut Context<Self>) {
        self.finding.query = Sought::Expression(own);
        self.recount(cx);
    }

    /// What is looked for, and what comes in its place, as the bar shows them.
    pub fn sought(&self) -> [&str; 2] {
        let query = &self.finding.query;
        [query.search(), query.replacement()]
    }

    /// Looks for something else, and goes to the first match from where the selection starts.
    pub fn look_for(&mut self, search: &str, cx: &mut Context<Self>) {
        let query = Query::new(search, self.finding.query.replacement());
        self.finding.query = Sought::Text(query);
        self.keys.hide_matches();
        self.recount(cx);
        if !self.finding.matches.is_empty() {
            let start = self.buffer.selection().range().start;
            self.buffer.select(Selection::at(start));
            self.find_next(cx);
        }
    }

    pub fn replace_with(&mut self, replacement: &str, cx: &mut Context<Self>) {
        self.keys.hide_matches();
        let query = Query::new(self.finding.query.search(), replacement);
        self.finding.query = Sought::Text(query);
        self.recount(cx);
    }

    fn recount(&mut self, cx: &mut Context<Self>) {
        self.finding.count(self.buffer.text());
        cx.notify();
    }

    pub fn found(&self) -> Found {
        let Finding {
            query,
            matches,
            has_more,
            ..
        } = &self.finding;
        if query.search().is_empty() {
            return Found::Unsaid;
        }
        let selected = self.buffer.selection().range();
        Found::Matches {
            chosen: matches.iter().position(|range| *range == selected),
            total: matches.len(),
            has_more: *has_more,
        }
    }

    pub fn find_next(&mut self, cx: &mut Context<Self>) {
        self.find(search::find_next, cx);
    }

    pub fn find_previous(&mut self, cx: &mut Context<Self>) {
        self.find(search::find_previous, cx);
    }

    /// The keys that look for something also work in a text that nobody can change. Tells whether it was one.
    pub(super) fn look_with(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        match command(key, Keyboard::of(cx)) {
            Some(command @ (Command::Find(_) | Command::GoToLine | Command::SelectWord)) => {
                self.act(command, cx)
            }
            Some(Command::Collapse) if self.finding.is_open => cx.emit(SourceEvent::StopsFinding),
            _ => return false,
        }
        true
    }

    fn find(
        &mut self,
        next: impl FnOnce(&Sought, &Text, Selection) -> Option<Selection>,
        cx: &mut Context<Self>,
    ) {
        let Finding { query, .. } = &self.finding;
        if !query.is_valid() {
            return cx.emit(SourceEvent::Finds);
        }
        let text = self.buffer.text().clone();
        if let Some(selection) = next(query, &text, self.buffer.selection()) {
            self.select_by(Way::Search, selection, cx);
            self.moved(false, cx);
            self.follows = Some(Follows::Selection);
        }
    }

    /// Replaces the match that is selected, and goes on to the next one.
    pub fn replace_next(&mut self, cx: &mut Context<Self>) {
        let text = self.buffer.text().clone();
        let selection = self.buffer.selection();
        let edit = search::replace_next(&self.finding.query, &text, selection);
        if let Some(edit) = edit.filter(|_| self.is_editable) {
            // After the last match there is none to select.
            if edit.selection == selection.moved(&edit.changes, Side::Before) {
                self.edit_along(edit, cx);
            } else {
                self.edit(edit, cx);
            }
            self.follows = Some(Follows::Selection);
        }
    }

    pub fn replace_all(&mut self, cx: &mut Context<Self>) {
        let text = self.buffer.text().clone();
        let edit = search::replace_all(&self.finding.query, &text, self.buffer.selection());
        if let Some(edit) = edit.filter(|_| self.is_editable) {
            self.edit_along(edit, cx);
            // The page stays where it is.
            self.follows = None;
        }
    }

    /// Something lies over the page from now on, and a caret should not be behind it.
    pub const fn cover(&mut self, covered: Covered) {
        self.finding.covered = covered;
    }

    /// Where it was drawn.
    pub fn bounds(&self) -> Bounds<Pixels> {
        Bounds::new(self.origin, self.room)
    }

    /// Where what is selected is, from the top left of the view.
    pub fn chosen_place(&self) -> Option<Chosen> {
        let laid = self.laid.as_ref()?;
        let selected = self.buffer.selection();
        if selected.is_empty() {
            return None;
        }
        let ends = [selected.anchor, selected.head];
        let ends = ends.map(|place| {
            laid.document
                .position(corso_content::source::Spot::at(place))
        });
        let (above, high) = laid.letters;
        let left = f64::from(laid.gutter + self.indent()) - self.sideways;
        let y = |y: f64| y - self.scroll + f64::from(above);
        Some(Chosen {
            top: y(ends[0].1.min(ends[1].1)),
            bottom: y(ends[0].1.max(ends[1].1)) + f64::from(high),
            right: left + ends[0].0.max(ends[1].0),
        })
    }
}
