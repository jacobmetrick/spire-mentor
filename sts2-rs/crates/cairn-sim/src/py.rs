//! Python semantics the port needs to give the same answers as mentor-accuracy's driver: truthiness, `==`,
//! `json.dumps` (divergence details are compared as the strings Python writes), `repr` (notes), and the
//! name helpers of `replay.py` (`snake`, `flat`, `card_key`) and `tape_replay.py` (`short`).
//!
//! Values the engine hands Python come from `pythonize` over a `serde_json::Value` without `preserve_order`,
//! so their dicts iterate in sorted key order: a [`Value`] is exactly what Python sees. Dicts the Python
//! driver builds itself keep insertion order: [`P::D`].

use serde_json::Value;

/// A Python value for a divergence's `recorded` / `engine`, or a note: an engine [`Value`], or a list or
/// dict built by the driver (insertion-ordered).
#[derive(Clone, Debug, PartialEq)]
pub enum P {
    V(Value),
    L(Vec<P>),
    D(Vec<(String, P)>),
}

impl From<Value> for P {
    fn from(v: Value) -> Self {
        P::V(v)
    }
}
impl From<&Value> for P {
    fn from(v: &Value) -> Self {
        P::V(v.clone())
    }
}
impl From<&str> for P {
    fn from(v: &str) -> Self {
        P::V(Value::from(v))
    }
}
impl From<String> for P {
    fn from(v: String) -> Self {
        P::V(Value::from(v))
    }
}
impl From<&String> for P {
    fn from(v: &String) -> Self {
        P::V(Value::from(v.as_str()))
    }
}
impl From<i64> for P {
    fn from(v: i64) -> Self {
        P::V(Value::from(v))
    }
}
impl From<usize> for P {
    fn from(v: usize) -> Self {
        P::V(Value::from(v))
    }
}
impl From<bool> for P {
    fn from(v: bool) -> Self {
        P::V(Value::from(v))
    }
}
impl From<Option<String>> for P {
    fn from(v: Option<String>) -> Self {
        v.map_or(P::V(Value::Null), P::from)
    }
}
impl From<&Key> for P {
    fn from(k: &Key) -> Self {
        P::L(vec![P::from(&k.0), P::from(k.1)])
    }
}
impl From<Key> for P {
    fn from(k: Key) -> Self {
        P::from(&k)
    }
}
impl<T> From<Vec<T>> for P
where
    P: From<T>,
{
    fn from(v: Vec<T>) -> Self {
        P::L(v.into_iter().map(P::from).collect())
    }
}

/// `None`.
pub const NONE: P = P::V(Value::Null);

/// A dict built in Python, in insertion order.
#[must_use]
pub fn dict(items: Vec<(&str, P)>) -> P {
    P::D(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

// ── truthiness, lookups, equality ────────────────────────────────────────

/// `bool(v)`.
#[must_use]
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

static NULL: Value = Value::Null;

/// `d.get(key)` (None when missing or `d` is no dict).
#[must_use]
pub fn get<'a>(d: &'a Value, key: &str) -> &'a Value {
    d.get(key).unwrap_or(&NULL)
}

/// `d.get(key) or default`-style chain helper: the value when truthy.
#[must_use]
pub fn or<'a>(a: &'a Value, b: &'a Value) -> &'a Value {
    if truthy(a) {
        a
    } else {
        b
    }
}

/// A list value's items (`x or []`).
#[must_use]
pub fn items(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// Python `==` on two JSON-shaped values (numbers compare by value, `True == 1`).
#[must_use]
pub fn py_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            if let (Some(i), Some(j)) = (x.as_i64(), y.as_i64()) {
                i == j
            } else if let (Some(i), Some(j)) = (x.as_u64(), y.as_u64()) {
                i == j
            } else {
                x.as_f64() == y.as_f64()
            }
        }
        (Value::Bool(x), Value::Number(n)) | (Value::Number(n), Value::Bool(x)) => {
            n.as_f64() == Some(if *x { 1.0 } else { 0.0 })
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| py_eq(v, w)))
        }
        _ => a == b,
    }
}

/// `x in lst`.
#[must_use]
pub fn contains(lst: &[Value], x: &Value) -> bool {
    lst.iter().any(|y| py_eq(y, x))
}

/// An int value (bools count, as in Python).
#[must_use]
pub fn as_int(v: &Value) -> Option<i64> {
    match v {
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)),
        _ => None,
    }
}

// ── str / repr / json.dumps ──────────────────────────────────────────────

fn py_float(f: f64) -> String {
    if f.is_nan() {
        "NaN".into()
    } else if f.is_infinite() {
        if f > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else if f.fract() == 0.0 && f.abs() < 1e16 {
        format!("{f:.1}")
    } else {
        format!("{f}")
    }
}

fn num_str(n: &serde_json::Number) -> String {
    if n.is_f64() {
        py_float(n.as_f64().unwrap_or(0.0))
    } else {
        n.to_string()
    }
}

fn dumps_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(ch),
            _ => {
                let mut buf = [0u16; 2];
                for u in ch.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
        }
    }
    out.push('"');
}

fn dumps_value(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&num_str(n)),
        Value::String(s) => dumps_str(s, out),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dumps_value(x, out);
            }
            out.push(']');
        }
        Value::Object(o) => {
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dumps_str(k, out);
                out.push_str(": ");
                dumps_value(x, out);
            }
            out.push('}');
        }
    }
}

fn dumps_p(p: &P, out: &mut String) {
    match p {
        P::V(v) => dumps_value(v, out),
        P::L(l) => {
            out.push('[');
            for (i, x) in l.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dumps_p(x, out);
            }
            out.push(']');
        }
        P::D(d) => {
            out.push('{');
            for (i, (k, x)) in d.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dumps_str(k, out);
                out.push_str(": ");
                dumps_p(x, out);
            }
            out.push('}');
        }
    }
}

/// `json.dumps(p, default=str)` (default separators, `ensure_ascii`).
#[must_use]
pub fn dumps(p: &P) -> String {
    let mut out = String::new();
    dumps_p(p, &mut out);
    out
}

/// `s[:n]` by code points.
#[must_use]
pub fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn repr_str(s: &str, out: &mut String) {
    let q = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    out.push(q);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(q);
}

fn repr_value(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("None"),
        Value::Bool(b) => out.push_str(if *b { "True" } else { "False" }),
        Value::Number(n) => out.push_str(&num_str(n)),
        Value::String(s) => repr_str(s, out),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                repr_value(x, out);
            }
            out.push(']');
        }
        Value::Object(o) => {
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                repr_str(k, out);
                out.push_str(": ");
                repr_value(x, out);
            }
            out.push('}');
        }
    }
}

fn repr_p(p: &P, out: &mut String) {
    match p {
        P::V(v) => repr_value(v, out),
        P::L(l) => {
            out.push('[');
            for (i, x) in l.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                repr_p(x, out);
            }
            out.push(']');
        }
        P::D(d) => {
            out.push('{');
            for (i, (k, x)) in d.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                repr_str(k, out);
                out.push_str(": ");
                repr_p(x, out);
            }
            out.push('}');
        }
    }
}

/// `repr(p)`.
#[must_use]
pub fn repr(p: &P) -> String {
    let mut out = String::new();
    repr_p(p, &mut out);
    out
}

/// `str(v)` (an f-string field).
#[must_use]
pub fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => repr(&P::V(other.clone())),
    }
}

/// `p.to_value()`: a driver-built value as JSON (dict order lost), for results.
#[must_use]
pub fn to_value(p: &P) -> Value {
    match p {
        P::V(v) => v.clone(),
        P::L(l) => Value::Array(l.iter().map(to_value).collect()),
        P::D(d) => Value::Object(d.iter().map(|(k, v)| (k.clone(), to_value(v))).collect()),
    }
}

// ── names (replay.py, tape_replay.py) ───────────────────────────────────

/// A card key, `(UPPER_SNAKE id, upgrades)`.
pub type Key = (String, i64);

/// `str(name or "")`.
fn name_str(name: &Value) -> String {
    if truthy(name) {
        py_str(name)
    } else {
        String::new()
    }
}

/// `replay.snake`: `'ShrinkerBeetle' / 'RELIC.WINGED_BOOTS' / 'debuffstrong'` -> comparable UPPER_SNAKE key.
#[must_use]
pub fn snake(name: &str) -> String {
    let s = ["RELIC.", "CARD.", "POTION."]
        .iter()
        .find(|p| name.starts_with(**p))
        .map_or(name, |_| name.split_once('.').map_or(name, |(_, b)| b));
    let mut out = String::with_capacity(s.len() + 4);
    if !s.contains('_') && s != s.to_uppercase() {
        let mut prev: Option<char> = None;
        for ch in s.chars() {
            if ch.is_ascii_uppercase()
                && prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
            {
                out.push('_');
            }
            out.push(ch);
            prev = Some(ch);
        }
    } else {
        out.push_str(s);
    }
    out.to_uppercase()
}

/// `replay.snake` of a value (`None` -> "").
#[must_use]
pub fn snake_v(name: &Value) -> String {
    snake(&name_str(name))
}

/// `replay.flat`.
#[must_use]
pub fn flat(name: &str) -> String {
    snake(name).replace('_', "")
}

/// `replay.flat` of a value.
#[must_use]
pub fn flat_v(name: &Value) -> String {
    flat(&name_str(name))
}

/// `tape_replay.short`: `CARD.STRIKE_REGENT` -> `STRIKE_REGENT` (`None` -> "").
#[must_use]
pub fn short(model: &str) -> String {
    model.split_once('.').map_or(model, |(_, b)| b).to_string()
}

/// `short` of a value.
#[must_use]
pub fn short_v(model: &Value) -> String {
    short(&name_str(model))
}

/// `replay.card_key` of a bare id (`card_key("X")`, `card_key({"id": "X"})`).
#[must_use]
pub fn card_key(id: &str) -> Key {
    card_key_up(id, 0)
}

/// `replay.card_key({"id": id, "up": up})`.
#[must_use]
pub fn card_key_up(id: &str, up: i64) -> Key {
    let (mut cid, mut up) = (id.to_string(), up);
    if let Some(stripped) = cid.strip_suffix('+') {
        cid = stripped.to_string();
        up = up.max(1);
    }
    let mut cid = snake(&cid);
    for suffix in ["_CARD", "_STATUS"] {
        if let Some(s) = cid.strip_suffix(suffix) {
            cid = s.to_string();
        }
    }
    (cid, up)
}

/// `replay.card_key(c)` of a card dict (`id`, `up` or `upgraded`) or a bare value.
#[must_use]
pub fn card_key_v(c: &Value) -> Key {
    if c.is_object() {
        let id = py_str(get(c, "id"));
        let up = or(or(get(c, "up"), get(c, "upgraded")), &Value::Null);
        card_key_up(&id, as_int(up).unwrap_or(0))
    } else {
        card_key(&py_str(c))
    }
}

/// `history_start.snake`: `re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower()`.
#[must_use]
pub fn snake_lower(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, ch) in name.chars().enumerate() {
        if i > 0 && ch.is_ascii_uppercase() {
            out.push('_');
        }
        out.push(ch);
    }
    out.to_lowercase()
}

/// `str.isupper()`.
#[must_use]
pub fn is_upper(s: &str) -> bool {
    let mut cased = false;
    for ch in s.chars() {
        if ch.is_lowercase() {
            return false;
        }
        if ch.is_uppercase() {
            cased = true;
        }
    }
    cased
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn snake_matches_replay_py() {
        assert_eq!(snake("ShrinkerBeetle"), "SHRINKER_BEETLE");
        assert_eq!(snake("RELIC.WINGED_BOOTS"), "WINGED_BOOTS");
        assert_eq!(snake("debuffstrong"), "DEBUFFSTRONG");
        assert_eq!(snake("Fire2Potion"), "FIRE2_POTION");
        assert_eq!(snake("CARD.Strike"), "STRIKE");
        assert_eq!(snake("EVENT.NEOW"), "EVENT.NEOW");
        assert_eq!(snake_v(&Value::Null), "");
        assert_eq!(flat("RELIC.SEAL_OF_GOLD"), "SEALOFGOLD");
        assert_eq!(flat("SealOfGold"), "SEALOFGOLD");
    }

    #[test]
    fn card_key_matches_replay_py() {
        assert_eq!(card_key("CARD.CHO_BARBS_CARD"), ("CHO_BARBS".into(), 0));
        assert_eq!(card_key("SlothStatus"), ("SLOTH".into(), 0));
        assert_eq!(card_key("Bash+"), ("BASH".into(), 1));
        assert_eq!(
            card_key_v(&json!({"id": "Anger", "upgraded": true})),
            ("ANGER".into(), 1)
        );
        assert_eq!(
            card_key_v(&json!({"id": "Anger", "up": 0, "upgraded": 2})),
            ("ANGER".into(), 2)
        );
        assert_eq!(card_key_v(&json!("CARD.WISH")), ("WISH".into(), 0));
    }

    #[test]
    fn history_snake_and_short() {
        assert_eq!(snake_lower("TreasureRoomRelics"), "treasure_room_relics");
        assert_eq!(snake_lower("FirePotion").to_uppercase(), "FIRE_POTION");
        assert_eq!(short("CARD.STRIKE_REGENT"), "STRIKE_REGENT");
        assert_eq!(short("PLAIN"), "PLAIN");
        assert!(is_upper("FIRE_POTION"));
        assert!(!is_upper("FirePotion"));
    }

    #[test]
    fn dumps_and_repr_match_python() {
        let p = dict(vec![
            ("b", P::from(json!([1, "x\u{e9}", null]))),
            ("a", P::from(1.5_f64.to_string())),
        ]);
        assert_eq!(dumps(&p), r#"{"b": [1, "x\u00e9", null], "a": "1.5"}"#);
        assert_eq!(
            dumps(&P::from(json!({"z": 1, "a": true}))),
            r#"{"a": true, "z": 1}"#
        );
        assert_eq!(
            repr(&P::from(vec!["it's".to_string(), "a".into()])),
            r#"["it's", 'a']"#
        );
        assert_eq!(repr(&P::from(json!([["SWIFT", 1]]))), "[['SWIFT', 1]]");
        assert_eq!(dumps(&P::from(json!(2.0))), "2.0");
    }

    #[test]
    fn py_eq_numbers_and_bools() {
        assert!(py_eq(&json!(0), &json!(false)));
        assert!(py_eq(&json!(1), &json!(1.0)));
        assert!(py_eq(&json!({"a": [1]}), &json!({"a": [1.0]})));
        assert!(!py_eq(&json!({"a": 1}), &json!({"a": 1, "b": null})));
    }
}
