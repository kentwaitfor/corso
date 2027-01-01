//! What the saved comments say, as text that can be selected.

use std::collections::HashMap;

use corso_review::{Comment, CommentId};
use corso_ui::color::Color;
use corso_ui::content::{Choices, Lettering, Place, Plain, Selection, selectable};
use gpui::prelude::*;
use gpui::{AnyElement, App, Entity, MouseButton, Pixels, div};

/// A longer comment ends with "…".
const LINES: usize = 2;

#[derive(Default)]
pub(super) struct Words(HashMap<CommentId, Entry>);

#[derive(Clone)]
struct Entry {
    text: Entity<Plain>,
    selection: Entity<Selection>,
}

impl Words {
    pub fn draw(
        &mut self,
        comment: &Comment,
        (size, color): (Pixels, Color),
        cx: &mut App,
    ) -> AnyElement {
        let lettering = Lettering {
            size,
            line_height: size * 1.4,
            color,
        };
        let choices = Choices::of(cx);
        let entry = self.0.entry(comment.id.clone()).or_insert_with(|| {
            let selection = cx.new(Selection::new);
            let text = cx.new(|cx| {
                Plain::new(&comment.text, lettering, choices.clone())
                    .at_most(LINES)
                    .selected_in(&selection, Place::default(), cx)
            });
            Entry { text, selection }
        });
        let Entry { text, selection } = entry.clone();
        text.update(cx, |text, cx| {
            text.set_text(&comment.text, cx);
            text.set_look(lettering, choices, cx);
        });
        // Paseo's app for phones has no text there that can be selected.
        if cfg!(target_os = "ios") {
            return text.into_any_element();
        }
        // A page has one selection only.
        let others = self.0.iter().filter(|(id, _)| **id != comment.id);
        let others: Vec<_> = others.map(|(_, entry)| entry.selection.clone()).collect();
        div()
            .capture_any_mouse_down(move |event, _, cx| {
                if event.button == MouseButton::Left {
                    for other in &others {
                        other.update(cx, Selection::clear);
                    }
                }
            })
            .child(selectable(&selection, text, cx))
            .into_any_element()
    }

    /// Forgets the comments that are gone.
    pub fn keep<'a>(&mut self, comments: impl Iterator<Item = &'a Comment>) {
        let here: Vec<_> = comments.map(|comment| &comment.id).collect();
        self.0.retain(|id, _| here.contains(&id));
    }
}
