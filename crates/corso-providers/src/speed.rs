//! How fast Codex answers. The settings know this option by an older name too, so more than Codex's adapter needs it.

use serde_json::{Map, Value};

use super::ProviderError;

pub const SPEED: &str = "service_tier";
/// The speed's name before there were more than two.
pub const OLD_SPEED: &str = "fast_mode";
pub const NORMAL: &str = "default";

/// Gives the speed its present name. Older clients and settings only know one other speed.
pub fn rename_speed(options: &mut Map<String, Value>) -> Result<(), ProviderError> {
    let Some(fast) = options.shift_remove(OLD_SPEED) else {
        return Ok(());
    };
    let speed = match fast {
        Value::Null => Value::Null,
        Value::Bool(fast) => if fast { "fast" } else { NORMAL }.into(),
        _ => {
            let why = "Codex fast_mode must be true, false or null";
            return Err(ProviderError(why.into()));
        }
    };
    options.entry(SPEED).or_insert(speed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_old_speed_counts_unless_there_is_a_new_one() {
        let renamed = |options: Value| {
            let mut options = options.as_object().cloned().unwrap();
            rename_speed(&mut options).map(|()| Value::from(options))
        };
        let fast = json!({ "service_tier": "fast" });
        assert_eq!(renamed(json!({ "fast_mode": true })), Ok(fast.clone()));
        let both = json!({ "fast_mode": false, "service_tier": "fast" });
        assert_eq!(renamed(both), Ok(fast));
        assert!(renamed(json!({ "fast_mode": "yes" })).is_err());
    }
}
