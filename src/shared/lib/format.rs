//! Numbers written for people.

/// Compact number: up to 4 decimals, trailing zeros trimmed.
pub fn fmt(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

pub fn fmt4(v: f64) -> String {
    format!("{v:.4}")
}
