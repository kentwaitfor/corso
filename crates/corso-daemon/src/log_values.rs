//! Fields of the log that are more than one text or number.

use std::fmt::{Debug, Formatter};
use std::sync::Arc;

use serde::Serialize;
use serde_json::{Map, Value};

/// No text that a program writes for people begins with this.
const MARK: &str = "\u{1}json:";

/// A value that the log keeps in its form. It is only written if somebody reads that level.
pub struct Json<T>(pub T);

impl<T: Serialize> Debug for Json<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        // The log goes on without a value that has no form in JSON.
        let text = serde_json::to_string(&self.0).unwrap_or_else(|_| "null".into());
        write!(f, "{MARK}{text}")
    }
}

/// The value again, if `text` comes from [`Json`].
pub fn read(text: &str) -> Option<Value> {
    serde_json::from_str(text.strip_prefix(MARK)?).ok()
}

/// What many lines about the same thing have in common. They get it as the field [`Shared::FIELD`].
#[derive(Clone, Default)]
pub struct Shared(Arc<Map<String, Value>>);

impl Shared {
    /// The log puts what is in this field among the others.
    pub const FIELD: &str = "shared";

    pub fn of(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Self {
        let named = |(name, value): (&str, Value)| (name.to_owned(), value);
        Self(Arc::new(fields.into_iter().map(named).collect()))
    }

    /// The same with one more. `None` and empty texts say nothing.
    pub fn with<'a>(mut self, name: &str, value: impl Into<Option<&'a str>>) -> Self {
        if let Some(value) = value.into().filter(|value| !value.is_empty()) {
            Arc::make_mut(&mut self.0).insert(name.into(), value.into());
        }
        self
    }

    /// The same with all that the object `more` has. `null` says nothing.
    pub fn and(mut self, more: Value) -> Self {
        if let Value::Object(more) = more {
            let more = more.into_iter().filter(|(_, value)| !value.is_null());
            Arc::make_mut(&mut self.0).extend(more);
        }
        self
    }
}

impl Debug for Shared {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        Json(&*self.0).fmt(f)
    }
}
