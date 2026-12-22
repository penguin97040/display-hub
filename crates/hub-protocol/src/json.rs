//! Reading free-form JSON from outside without giving serde_json's private member names a meaning.
//!
//! serde_json passes some of its own types through serde as an object whose one member has a private
//! name. When it reads a [`Value`] and an object's first member is `$serde_json::private::RawValue`,
//! it parses that member's string as JSON and puts the result in the object's place. That needs its
//! `raw_value` feature, which other crates turn on in every program here. So a sender could slip in
//! JSON that no check on the text it sent has seen.
//!
//! A field of a request body that holds free-form JSON is read with one of the functions here, named
//! in `#[serde(deserialize_with = "…")]`. They build the value themselves, so the name is refused
//! where it is read, before anything could be swapped.

use std::fmt;

use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

/// How every private member name of serde_json's starts.
pub const PRIVATE_NAME_PREFIX: &str = "$serde_json::private::";

/// Any JSON value.
pub fn value<'de, D: Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
    Checked::deserialize(d).map(|v| v.0)
}

/// Any JSON value, with `null` read as `None`. Add `default` for a member that may be absent.
pub fn optional_value<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Ok(Option::<Checked>::deserialize(d)?.map(|v| v.0))
}

/// A JSON object, with `null` read as `None`. Add `default` for a member that may be absent.
pub fn optional_object<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Map<String, Value>>, D::Error> {
    Ok(Option::<CheckedObject>::deserialize(d)?.map(|o| o.0))
}

struct Checked(Value);

struct CheckedObject(Map<String, Value>);

impl<'de> Deserialize<'de> for Checked {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(ValueVisitor).map(Self)
    }
}

impl<'de> Deserialize<'de> for CheckedObject {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_map(ObjectVisitor).map(Self)
    }
}

/// Reads an object's members, refusing a private name at any depth. A repeated name keeps its last
/// value, as in serde_json.
fn members<'de, A: MapAccess<'de>>(mut map: A) -> Result<Map<String, Value>, A::Error> {
    let mut out = Map::new();
    // The name arrives unescaped, so writing it with `\u` escapes makes no difference.
    while let Some(name) = map.next_key::<String>()? {
        if name.starts_with(PRIVATE_NAME_PREFIX) {
            return Err(A::Error::custom(format_args!(
                "a member name starts with {PRIVATE_NAME_PREFIX:?}, which isn't allowed"
            )));
        }
        out.insert(name, map.next_value::<Checked>()?.0);
    }
    Ok(out)
}

struct ObjectVisitor;

impl<'de> Visitor<'de> for ObjectVisitor {
    type Value = Map<String, Value>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a map")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        members(map)
    }
}

/// Builds the same [`Value`] serde_json would, but for the private names.
struct ValueVisitor;

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_unit<E: Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E: Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_u64<E: Error>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_i64<E: Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_f64<E: Error>(self, v: f64) -> Result<Value, E> {
        Ok(Number::from_f64(v).map_or(Value::Null, Value::Number))
    }

    fn visit_str<E: Error>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }

    fn visit_string<E: Error>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(v) = seq.next_element::<Checked>()? {
            out.push(v.0);
        }
        Ok(Value::Array(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Value, A::Error> {
        members(map).map(Value::Object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, serde::Deserialize)]
    struct Body {
        #[serde(deserialize_with = "value")]
        any: Value,
        #[serde(default, deserialize_with = "optional_value")]
        maybe: Option<Value>,
        #[serde(default, deserialize_with = "optional_object")]
        object: Option<Map<String, Value>>,
    }

    fn read(s: &str) -> Result<Body, String> {
        serde_json::from_str(s).map_err(|e| e.to_string())
    }

    #[test]
    fn reads_what_serde_json_reads() {
        for text in [
            "null",
            "true",
            "0",
            "18446744073709551615",
            "-9223372036854775808",
            "18446744073709551616",
            "-0",
            "1.0",
            "2.5e-3",
            r#""k\u0101piti \n""#,
            "[]",
            "{}",
            r#"{"b":[1,{"a":null}],"a":{"":"$serde_json::private::RawValue"},"b":2}"#,
            r#"{"$serde_json":1,"serde_json::private::RawValue":2,"$serde_json::private":3}"#,
        ] {
            let expected: Value = serde_json::from_str(text).unwrap();
            let b = read(&format!(
                r#"{{"any":{text},"maybe":{text},"object":{{"a":{text}}}}}"#
            ))
            .unwrap();
            assert_eq!(b.any, expected, "{text}");
            assert_eq!(b.maybe, Some(expected.clone()).filter(|v| !v.is_null()), "{text}");
            assert_eq!(b.object.unwrap()["a"], expected, "{text}");
        }
    }

    #[test]
    fn absent_null_and_mistyped_members() {
        let b = read(r#"{"any":1}"#).unwrap();
        assert_eq!((b.maybe, b.object), (None, None));
        let b = read(r#"{"any":1,"maybe":null,"object":null}"#).unwrap();
        assert_eq!((b.maybe, b.object), (None, None));
        assert!(read("{}").unwrap_err().contains("missing field `any`"));
        for bad in ["1", "[]", r#""x""#] {
            let e = read(&format!(r#"{{"any":1,"object":{bad}}}"#)).unwrap_err();
            assert!(e.contains("expected a map"), "{e}");
        }
        // serde_json's own depth limit still applies.
        let deep = format!(r#"{{"any":{}{}}}"#, "[".repeat(200), "]".repeat(200));
        assert!(read(&deep).unwrap_err().contains("recursion limit"));
    }

    #[test]
    fn refuses_private_names_wherever_they_are() {
        for name in [
            "$serde_json::private::RawValue",
            r"\u0024serde_json::private::RawValue",
            r"$serde_json\u003a:private::RawValue",
            "$serde_json::private::Number",
            "$serde_json::private::",
        ] {
            for value in [
                format!(r#"{{"{name}":"1"}}"#),
                format!(r#"{{"{name}":"1","a":1}}"#),
                format!(r#"{{"a":1,"{name}":"1"}}"#),
                format!(r#"{{"a":[1,{{"b":{{"{name}":"1"}}}}]}}"#),
            ] {
                for body in [
                    format!(r#"{{"any":{value}}}"#),
                    format!(r#"{{"any":1,"maybe":{value}}}"#),
                    format!(r#"{{"any":1,"object":{value}}}"#),
                ] {
                    let e = read(&body).unwrap_err();
                    assert!(e.contains("isn't allowed"), "{body}: {e}");
                }
            }
        }
    }
}
