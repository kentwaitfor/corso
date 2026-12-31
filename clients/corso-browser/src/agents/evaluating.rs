//! JavaScript that an agent runs in a page.

use serde_json::{Value, json};

use super::elements::SeenElement;
use super::input::Call;
use super::text::{first, length};

const MOST_RESULT: usize = 80_000;
const PREVIEW: usize = 79_000;
const MOST_ERROR: usize = 2_000;
const INVALID: &str = "Browser evaluate returned an invalid result.";

/// A function that an agent has written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function(String);

/// What it gave, as JSON. If that is too long, it is a text with the beginning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evaluated {
    pub json: String,
    pub is_cut: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotEvaluated {
    /// The element for the function is gone.
    Gone,
    Threw(String),
}

impl NotEvaluated {
    pub fn threw(says: &str) -> Self {
        Self::Threw(first(says, MOST_ERROR).into())
    }
}

impl Function {
    pub fn new(source: String) -> Self {
        Self(source)
    }

    /// Tells whether it can be compiled, in Chromium's own words. It does nothing to the page.
    pub fn tries(&self) -> Call {
        let params = json!({
            "expression": format!("({})", self.0), "throwOnSideEffect": true, "timeout": 1000,
        });
        ("Runtime.evaluate", params)
    }

    /// What is wrong with it, if anything is. What it throws while it runs is no matter yet: that comes with the path
    /// to it.
    pub fn mistake(told: &Value) -> Option<NotEvaluated> {
        let says = told.pointer("/exceptionDetails/exception/description");
        let says = says?.as_str()?.strip_prefix("SyntaxError: ")?;
        (!says.contains('\n')).then(|| NotEvaluated::threw(says))
    }

    /// The function goes into the script as it is, because a page can forbid `eval`.
    pub fn script(&self, element: Option<&SeenElement>) -> String {
        let script = include_str!("scripts/evaluate.js");
        let element = element.map_or_else(
            || "null".into(),
            |element| format!("() => {}", element.expression()),
        );
        format!("({script})(() => ({}), {element})", self.0)
    }
}

impl Evaluated {
    pub fn read(told: &Value) -> Result<Self, NotEvaluated> {
        if let (Some(true), Some(json)) = (
            told.get("ok").and_then(Value::as_bool),
            told.get("resultJson").and_then(Value::as_str),
        ) {
            let is_cut = told.get("truncated") == Some(&Value::Bool(true));
            return Ok(Self::capped(json, is_cut));
        }
        if told.get("staleRef") == Some(&Value::Bool(true)) {
            return Err(NotEvaluated::Gone);
        }
        let says = told.get("error").and_then(Value::as_str);
        Err(NotEvaluated::threw(says.unwrap_or(INVALID)))
    }

    fn capped(json: &str, is_cut: bool) -> Self {
        match length(json) <= MOST_RESULT {
            true => Self {
                json: json.into(),
                is_cut,
            },
            false => Self {
                json: json!(first(json, PREVIEW)).to_string(),
                is_cut: true,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_result_is_cut() {
        let read = |json: &str| Evaluated::read(&json!({ "ok": true, "resultJson": json }));
        let short = read("[1]").unwrap();
        assert_eq!((short.json.as_str(), short.is_cut), ("[1]", false));
        let long = read(&"1".repeat(80_001)).unwrap();
        assert_eq!((long.json.len(), long.is_cut), (79_002, true));
    }

    #[test]
    fn an_agent_hears_what_went_wrong() {
        let read = |told: Value| Evaluated::read(&told).unwrap_err();
        assert_eq!(read(json!({ "staleRef": true })), NotEvaluated::Gone);
        let NotEvaluated::Threw(says) = read(json!({ "error": "a".repeat(3_000) })) else {
            panic!("it threw");
        };
        assert_eq!(says.len(), MOST_ERROR);
        for broken in [json!(null), json!({ "ok": true }), json!(1)] {
            assert_eq!(read(broken), NotEvaluated::Threw(INVALID.into()));
        }
        let mistake = |says: &str| {
            let told = json!({ "exceptionDetails": { "exception": { "description": says } } });
            Function::mistake(&told)
        };
        let wrong = NotEvaluated::Threw("Unexpected token ')'".into());
        assert_eq!(mistake("SyntaxError: Unexpected token ')'"), Some(wrong));
        assert_eq!(mistake("SyntaxError: Own\n    at <anonymous>:1:1"), None);
        assert_eq!(mistake("EvalError: Possible side-effect"), None);
        assert_eq!(Function::mistake(&json!({})), None);
    }
}
