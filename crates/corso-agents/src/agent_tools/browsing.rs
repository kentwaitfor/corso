//! Checks what an agent passes to the tools for web pages.

use serde_json::{Map, Value};
use url::Url;

const NOT_THE_WEB: &str = "URL must use http/https only";
const NO_ID: &str = "browserId must be a real id returned by browser_new_tab or browser_list_tabs";
const NO_CONDITION: &str = "browser_wait requires exactly one of text or url";

/// Whether the tool is one of these.
pub fn is_one(tool: &str) -> bool {
    tool.starts_with("browser_")
}

/// Puts an address into the form that apps take. The schema says nothing about it.
pub fn mistake(tool: &str, field: &str, text: &mut String) -> Option<String> {
    if !matches!(
        (tool, field),
        ("browser_new_tab" | "browser_navigate", "url")
    ) {
        return None;
    }
    match address(text.trim_matches(is_space)) {
        Some(address) => {
            *text = address;
            None
        }
        None => Some(NOT_THE_WEB.into()),
    }
}

/// What JavaScript counts as space.
fn is_space(letter: char) -> bool {
    letter == '\u{feff}' || (letter.is_whitespace() && letter != '\u{85}')
}

fn address(text: &str) -> Option<String> {
    let is_web =
        |text: &str| Url::parse(text).is_ok_and(|url| matches!(url.scheme(), "http" | "https"));
    let scheme = text.split_once("://").map(|(scheme, _)| scheme);
    if scheme.is_some_and(|it| it.eq_ignore_ascii_case("http") || it.eq_ignore_ascii_case("https"))
    {
        return is_web(text).then(|| text.to_owned());
    }
    let is_scheme = |text: &str| {
        text.starts_with(|first: char| first.is_ascii_alphabetic())
            && text
                .chars()
                .all(|one| one.is_ascii_alphanumeric() || "+.-".contains(one))
    };
    if text.is_empty() || text.contains(is_space) || scheme.is_some_and(is_scheme) {
        return None;
    }
    let text = format!("http://{text}");
    is_web(&text).then_some(text)
}

/// Whether a text breaks a pattern of the schemas. There are only two.
pub fn breaks(pattern: &str, text: &str) -> bool {
    match pattern {
        REF => !is_ref(text),
        TAB => !is_tab(text),
        _ => false,
    }
}

const REF: &str = r"^@e\d+$";
const TAB: &str =
    r"^(?:[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}|\d{13,}-[0-9a-f]+)$";

/// An element of a page, such as `@e12`.
fn is_ref(text: &str) -> bool {
    let number = text.strip_prefix("@e").unwrap_or_default();
    !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())
}

/// A UUID of version 4, or a time and a random part. Paseo takes capitals too.
fn is_tab(text: &str) -> bool {
    let is_hex = |text: &str| text.bytes().all(|digit| digit.is_ascii_hexdigit());
    let parts: Vec<_> = text.split('-').collect();
    match *parts {
        [time, random] => {
            time.len() >= 13
                && time.bytes().all(|digit| digit.is_ascii_digit())
                && !random.is_empty()
                && is_hex(random)
        }
        [_, _, version, variant, _] => {
            parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12])
                && parts.iter().all(|part| is_hex(part))
                && version.starts_with('4')
                && variant.starts_with(['8', '9', 'a', 'b', 'A', 'B'])
        }
        _ => false,
    }
}

/// Says in Paseo's words what is wrong with the name of a tab.
pub fn reworded(mistakes: &mut [String]) {
    const TAB: &str = "browserId: ";
    for mistake in mistakes {
        if mistake.starts_with(TAB) {
            *mistake = format!("{TAB}{NO_ID}");
        }
    }
}

/// Waiting needs one thing to wait for.
pub fn no_condition(tool: &str, given: &Map<String, Value>) -> Option<String> {
    let has = |name: &str| given.get(name).is_some_and(|value| value != "");
    (tool == "browser_wait" && has("text") == has("url")).then(|| NO_CONDITION.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_tools::TOOLS;

    #[test]
    fn every_pattern_of_the_tools_is_known() {
        fn look(schema: &Value) {
            match schema {
                Value::Object(fields) => {
                    if let Some(Value::String(pattern)) = fields.get("pattern") {
                        assert!([REF, TAB].contains(&&**pattern), "{pattern}");
                    }
                    fields.values().for_each(look);
                }
                Value::Array(items) => items.iter().for_each(look),
                _ => {}
            }
        }
        TOOLS.iter().for_each(|tool| look(&tool.input));
        assert_eq!(TOOLS.iter().filter(|tool| is_one(&tool.name)).count(), 23);
    }

    /// Found by asking Paseo's own patterns.
    #[test]
    fn tabs_and_elements_have_certain_names() {
        for good in ["@e1", "@e0012"] {
            assert!(!breaks(REF, good), "{good}");
        }
        for wrong in ["", "@e", "e1", "@e1 ", "@e1\n", "@E1", "@e-1", "@e٣"] {
            assert!(breaks(REF, wrong), "{wrong}");
        }
        for good in [
            "11111111-1111-4111-8111-111111111111",
            "ABCDEF00-1111-4111-B111-111111111111",
            "1234567890123-a",
            "12345678901234567-0F",
        ] {
            assert!(!breaks(TAB, good), "{good}");
        }
        for wrong in [
            "",
            "tab-1",
            "123456789012-a",
            "1234567890123-",
            "1234567890123-g",
            "11111111-1111-1111-8111-111111111111",
            "11111111-1111-4111-7111-111111111111",
            "11111111-1111-4111-8111-11111111111",
        ] {
            assert!(breaks(TAB, wrong), "{wrong}");
        }
    }
}
