//! The row for the time that Codex waits with its own tool.

use corso_core::timeline::{ToolCall, ToolStatus};
use serde_json::{Value, json};

use super::conversation::text;

/// Codex does not say in the item whether it still sleeps.
pub fn row(item: &Value, sleeps: bool) -> Option<ToolCall> {
    if item["type"] != "sleep" {
        return None;
    }
    let length = item["durationMs"].as_f64().filter(|length| *length > 0.0);
    let length = length.map(spoken);
    let (verb, status) = match sleeps {
        true => ("Sleeping", ToolStatus::Running),
        false => ("Slept", ToolStatus::Completed),
    };
    let mut detail = json!({ "type": "plain_text", "text": verb });
    if let Some(length) = length {
        detail["text"] = format!("{verb} for {length}").into();
        detail["label"] = length.into();
    }
    Some(ToolCall {
        call_id: text(&item["id"])?,
        agent_message: None,
        name: "sleep".into(),
        mcp: None,
        status,
        error: None,
        detail,
        metadata: None,
    })
}

/// The two largest units, such as `1m 30s`.
fn spoken(milliseconds: f64) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is a positive length, and only whole seconds count"
    )]
    let seconds = (milliseconds / 1000.0) as u64;
    let two = |large: u64, unit: &str, small: u64, rest: &str| match small {
        0 => format!("{large}{unit}"),
        _ => format!("{large}{unit} {small}{rest}"),
    };
    match (seconds, seconds / 60) {
        (0, _) => "<1s".into(),
        (_, 0) => format!("{seconds}s"),
        (_, minutes @ 1..60) => two(minutes, "m", seconds % 60, "s"),
        (_, minutes) => two(minutes / 60, "h", minutes % 60, "m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_has_at_most_two_units() {
        for (length, shown) in [
            (1.0, "<1s"),
            (59_999.0, "59s"),
            (60_000.0, "1m"),
            (90_500.0, "1m 30s"),
            (3_600_000.0, "1h"),
            (7_530_000.0, "2h 5m"),
        ] {
            assert_eq!(spoken(length), shown);
        }
    }

    #[test]
    fn a_row_tells_whether_codex_still_sleeps() {
        let item = json!({ "type": "sleep", "id": "s", "durationMs": 2000 });
        let sleeps = row(&item, true).unwrap();
        assert_eq!(sleeps.status, ToolStatus::Running);
        assert_eq!(sleeps.detail["text"], "Sleeping for 2s");
        let slept = row(&json!({ "type": "sleep", "id": "s" }), false).unwrap();
        assert_eq!(slept.status, ToolStatus::Completed);
        assert_eq!(
            slept.detail,
            json!({ "type": "plain_text", "text": "Slept" })
        );
    }
}
