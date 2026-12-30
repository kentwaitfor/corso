//! What the user can set in a conversation with a provider of a plugin.

use corso_core::agents::{Choice, Setting};
use serde_json::{Map, Value};

use super::wire::{OldSetting, Settings};

type Options = Map<String, Value>;

/// The settings with their values. The last part says whether the provider still speaks of `settings`, so that it also
/// has to hear of them under that name.
pub(crate) fn read(set: &Settings) -> (Vec<Setting>, Options, bool) {
    if set.controls.is_some() || set.provider_options.is_some() {
        let options = set.provider_options.clone().unwrap_or_default();
        return (set.controls.clone().unwrap_or_default(), options, false);
    }
    let filled = |text: &Option<String>| text.clone().filter(|text| !text.is_empty());
    let mut options = Map::new();
    let settings = set.settings.iter().flatten().map(|setting| match setting {
        OldSetting::Toggle {
            id,
            label,
            description,
            value,
        } => {
            options.insert(id.clone(), (*value).into());
            Setting::Toggle {
                key: id.clone(),
                label: label.clone(),
                description: filled(description),
                tooltip: None,
                icon: None,
            }
        }
        OldSetting::Select {
            id,
            label,
            description,
            value,
            options: choices,
        } => {
            options.insert(id.clone(), value.clone().into());
            let choices = choices.iter().map(|choice| Choice {
                value: choice.value.clone(),
                label: choice.label.clone(),
            });
            Setting::Select {
                key: id.clone(),
                label: label.clone(),
                description: filled(description),
                tooltip: None,
                icon: None,
                desktop_trigger: None,
                default_value: None,
                choices: choices.collect(),
            }
        }
    });
    let settings = settings.collect();
    (settings, options, true)
}

/// JavaScript has only one kind of number.
fn is_same(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Number(one), Value::Number(other)) => one.as_f64() == other.as_f64(),
        (Value::Array(one), Value::Array(other)) => {
            one.len() == other.len()
                && one
                    .iter()
                    .zip(other)
                    .all(|(one, other)| is_same(one, other))
        }
        (Value::Object(one), Value::Object(other)) => {
            let has = |(name, value)| other.get(name).is_some_and(|other| is_same(value, other));
            one.len() == other.len() && one.iter().all(has)
        }
        _ => one == other,
    }
}

/// The options that are set to something else than in `known`.
pub(crate) fn differences(now: &Options, known: &Options) -> Options {
    let is_new = |name: &String, value: &Value| {
        let known = known.get(name);
        !known.is_some_and(|known| is_same(known, value))
    };
    let new = now.iter().filter(|(name, value)| is_new(name, value));
    new.map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// The same, with `null` for those in `told` that the provider no longer speaks of. They are as if nobody had chosen.
pub(crate) fn changes(now: &Options, known: &Options, told: &Options) -> Options {
    let mut changes = differences(now, known);
    for name in told.keys() {
        if !now.contains_key(name) && known.get(name) != Some(&Value::Null) {
            changes.insert(name.clone(), Value::Null);
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn options(value: Value) -> Options {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn older_settings_are_options_too() {
        let set = json!({
            "modes": [],
            "settings": [
                {"type": "toggle", "id": "fast", "label": "Fast", "description": "", "value": true},
                {
                    "type": "select", "id": "voice", "label": "Voice", "value": null,
                    "options": [{"value": "low", "label": "Low"}],
                },
            ],
        });
        let (settings, values, is_old) = read(&serde_json::from_value(set).unwrap());
        assert!(is_old);
        assert_eq!(values, options(json!({"fast": true, "voice": null})));
        let shown = json!([
            {"type": "toggle", "key": "fast", "label": "Fast"},
            {
                "type": "select", "key": "voice", "label": "Voice",
                "choices": [{"value": "low", "label": "Low"}],
            },
        ]);
        assert_eq!(serde_json::to_value(settings).unwrap(), shown);
    }

    #[test]
    fn options_that_the_provider_dropped_are_taken_away() {
        let known = options(json!({"a": 1, "b": "x", "c": null}));
        let now = options(json!({"a": 1.0, "d": true}));
        let changed = options(json!({"b": null, "d": true}));
        assert_eq!(changes(&now, &known, &known), changed);
        assert_eq!(changes(&now, &options(json!({"b": 1})), &Map::new()), now);
    }
}
