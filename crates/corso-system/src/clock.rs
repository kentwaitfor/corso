//! The time, as Paseo writes it.

/// Such as `2026-01-01T00:00:00.000Z`.
pub fn now() -> String {
    format!("{:.3}", jiff::Timestamp::now())
}
