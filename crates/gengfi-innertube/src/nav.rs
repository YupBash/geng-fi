//! JSON navigation helpers for deeply nested InnerTube payloads.

use serde_json::Value;

/// Follows a path of object keys / array indices: `get(v, &["a", "0", "b"])`.
/// Numeric segments index arrays. Returns `None` at the first missing step.
pub fn get<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = v;
    for seg in path {
        cur = match cur {
            Value::Object(map) => map.get(*seg)?,
            Value::Array(arr) => arr.get(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// String at `path`.
pub fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    get(v, path)?.as_str()
}

/// Concatenated `runs[*].text` of a text object (`{"runs":[...]}` or `{"simpleText":..}`).
pub fn text(v: &Value) -> Option<String> {
    if let Some(s) = v.get("simpleText").and_then(Value::as_str) {
        return Some(s.to_owned());
    }
    if let Some(s) = v.get("content").and_then(Value::as_str) {
        return Some(s.to_owned());
    }
    let runs = v.get("runs")?.as_array()?;
    let mut out = String::new();
    for r in runs {
        if let Some(t) = r.get("text").and_then(Value::as_str) {
            out.push_str(t);
        }
    }
    Some(out)
}

/// Depth-first search for the first value stored under `key` (bounded depth).
pub fn find_key<'a>(v: &'a Value, key: &str, max_depth: usize) -> Option<&'a Value> {
    if max_depth == 0 {
        return None;
    }
    match v {
        Value::Object(map) => {
            if let Some(found) = map.get(key) {
                return Some(found);
            }
            map.values().find_map(|x| find_key(x, key, max_depth - 1))
        }
        Value::Array(arr) => arr.iter().find_map(|x| find_key(x, key, max_depth - 1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn navigation() {
        let v = json!({"a": [{"b": {"runs": [{"text": "x"}, {"text": "y"}]}}]});
        assert_eq!(text(get(&v, &["a", "0", "b"]).unwrap()).unwrap(), "xy");
        assert!(get(&v, &["a", "1"]).is_none());
        assert_eq!(find_key(&v, "text", 10).unwrap(), "x");
    }
}
