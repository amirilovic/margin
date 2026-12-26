//! A check of a tool call's input against the tool's `inputSchema`, for `margin call`.
//!
//! The editors validate their own input too, but their messages do not name the field. This
//! check covers the keywords the shipped `tools.json` files use and ignores the rest, so an
//! input that passes can still be refused by the tool. Its job is a clear `bad_input` for the
//! common mistakes, before anything runs.

use serde_json::Value;

/// The input does not fit the schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputError {
    /// Where, as `input`, `input.a`, `input.cells[1].value`.
    pub field: String,
    pub message: String,
}

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

impl std::error::Error for InputError {}

/// Checks `input` against `schema`. The first problem found is returned.
///
/// Keywords: `type` (a name or a list of names, `integer` versus `number`), `properties`,
/// `required`, `additionalProperties: false`, `items`, `enum`, `minimum`, `maximum`,
/// `exclusiveMinimum`, `minItems`, `maxItems`, `minLength`, `maxLength`, `anyOf` and `oneOf`
/// (the input must fit at least one branch). Other keywords are ignored.
pub fn check(schema: &Value, input: &Value) -> Result<(), InputError> {
    walk(schema, input, "input")
}

fn fail(field: &str, message: impl Into<String>) -> Result<(), InputError> {
    Err(InputError {
        field: field.to_string(),
        message: message.into(),
    })
}

fn walk(schema: &Value, value: &Value, field: &str) -> Result<(), InputError> {
    let Some(schema) = schema.as_object() else {
        // `true`, `{}` and anything that is not a schema accept every value.
        return Ok(());
    };
    for key in ["anyOf", "oneOf"] {
        if let Some(branches) = schema.get(key).and_then(Value::as_array)
            && !branches.is_empty()
        {
            let mut first_error = None;
            let fits = branches
                .iter()
                .any(|branch| match walk(branch, value, field) {
                    Ok(()) => true,
                    Err(err) => {
                        first_error.get_or_insert(err);
                        false
                    }
                });
            if !fits {
                // The first branch's complaint names the field; the others are alternatives.
                let detail = first_error.map(|e| e.to_string()).unwrap_or_default();
                return fail(
                    field,
                    format!(
                        "does not fit any of the {} allowed shapes ({detail})",
                        branches.len()
                    ),
                );
            }
        }
    }
    if let Some(types) = schema.get("type") {
        let names: Vec<&str> = match types {
            Value::String(name) => vec![name.as_str()],
            Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        if !names.is_empty() && !names.iter().any(|name| is_type(name, value)) {
            return fail(
                field,
                format!("must be {}, not {}", a_type(&names), type_of(value)),
            );
        }
    }
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array)
        && !allowed.contains(value)
    {
        let list: Vec<String> = allowed.iter().map(Value::to_string).collect();
        return fail(field, format!("must be one of {}", list.join(", ")));
    }
    if let Some(number) = value.as_f64() {
        if let Some(min) = schema.get("minimum").and_then(Value::as_f64)
            && number < min
        {
            return fail(field, format!("must be at least {}", show(min)));
        }
        if let Some(max) = schema.get("maximum").and_then(Value::as_f64)
            && number > max
        {
            return fail(field, format!("must be at most {}", show(max)));
        }
        if let Some(min) = schema.get("exclusiveMinimum").and_then(Value::as_f64)
            && number <= min
        {
            return fail(field, format!("must be more than {}", show(min)));
        }
    }
    if let Some(text) = value.as_str() {
        let length = text.chars().count() as u64;
        if let Some(min) = schema.get("minLength").and_then(Value::as_u64)
            && length < min
        {
            return fail(field, format!("must have at least {min} characters"));
        }
        if let Some(max) = schema.get("maxLength").and_then(Value::as_u64)
            && length > max
        {
            return fail(field, format!("must have at most {max} characters"));
        }
    }
    if let Some(items) = value.as_array() {
        let length = items.len() as u64;
        if let Some(min) = schema.get("minItems").and_then(Value::as_u64)
            && length < min
        {
            return fail(field, format!("must have at least {min} items"));
        }
        if let Some(max) = schema.get("maxItems").and_then(Value::as_u64)
            && length > max
        {
            return fail(field, format!("must have at most {max} items"));
        }
        if let Some(item_schema) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                walk(item_schema, item, &format!("{field}[{index}]"))?;
            }
        }
    }
    if let Some(object) = value.as_object() {
        let properties = schema.get("properties").and_then(Value::as_object);
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for name in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(name) {
                    return fail(&join(field, name), "is required");
                }
            }
        }
        if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
            for name in object.keys() {
                if !properties.is_some_and(|p| p.contains_key(name)) {
                    return fail(&join(field, name), "is not a field of this tool");
                }
            }
        }
        if let Some(properties) = properties {
            for (name, sub) in properties {
                if let Some(inner) = object.get(name) {
                    walk(sub, inner, &join(field, name))?;
                }
            }
        }
    }
    Ok(())
}

fn join(field: &str, name: &str) -> String {
    format!("{field}.{name}")
}

fn is_type(name: &str, value: &Value) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "number" => value.is_number(),
        "integer" => {
            value.is_i64()
                || value.is_u64()
                || value
                    .as_f64()
                    .is_some_and(|n| n.is_finite() && n.fract() == 0.0)
        }
        // A type name this check does not know accepts the value.
        _ => true,
    }
}

fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn a_type(names: &[&str]) -> String {
    let words: Vec<String> = names
        .iter()
        .map(|name| match *name {
            "object" => "an object".to_string(),
            "array" => "an array".to_string(),
            "string" => "a string".to_string(),
            "boolean" => "a boolean".to_string(),
            "integer" => "an integer".to_string(),
            "number" => "a number".to_string(),
            "null" => "null".to_string(),
            other => other.to_string(),
        })
        .collect();
    words.join(" or ")
}

fn show(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{number:.0}")
    } else {
        number.to_string()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    fn fails(schema: Value, input: Value) -> InputError {
        check(&schema, &input).unwrap_err()
    }

    #[test]
    fn a_missing_required_field_is_named() {
        let schema =
            json!({"type": "object", "properties": {"a": {"type": "string"}}, "required": ["a"]});
        let err = fails(schema.clone(), json!({}));
        assert_eq!(err.field, "input.a");
        assert!(err.message.contains("required"));
        assert!(check(&schema, &json!({"a": "x"})).is_ok());
    }

    #[test]
    fn a_wrong_type_names_the_path_into_arrays_and_objects() {
        let schema = json!({"type": "object", "properties": {"cells": {"type": "array", "items": {
            "type": "object", "properties": {"value": {"type": "string"}}
        }}}});
        let err = fails(schema, json!({"cells": [{"value": "a"}, {"value": 2}]}));
        assert_eq!(err.field, "input.cells[1].value");
        assert!(err.message.contains("a string"), "{}", err.message);
    }

    #[test]
    fn integer_and_number_differ() {
        let integer = json!({"type": "integer"});
        let number = json!({"type": "number"});
        assert!(check(&integer, &json!(3)).is_ok());
        assert!(check(&integer, &json!(3.0)).is_ok());
        assert_eq!(fails(integer, json!(3.5)).field, "input");
        assert!(check(&number, &json!(3.5)).is_ok());
        assert!(check(&number, &json!("3")).is_err());
    }

    #[test]
    fn a_list_of_types_accepts_each() {
        let schema = json!({"type": ["string", "null"]});
        assert!(check(&schema, &json!("a")).is_ok());
        assert!(check(&schema, &Value::Null).is_ok());
        assert!(check(&schema, &json!(1)).is_err());
    }

    #[test]
    fn an_unknown_field_is_refused_only_with_additional_properties_false() {
        let closed =
            json!({"type": "object", "properties": {"a": {}}, "additionalProperties": false});
        let err = fails(closed, json!({"a": 1, "b": 2}));
        assert_eq!(err.field, "input.b");
        let open = json!({"type": "object", "properties": {"a": {}}});
        assert!(check(&open, &json!({"a": 1, "b": 2})).is_ok());
    }

    #[test]
    fn enum_and_bounds_are_checked() {
        let schema = json!({"type": "object", "properties": {
            "mode": {"enum": ["a", "b"]},
            "n": {"type": "integer", "minimum": 1, "maximum": 5},
            "x": {"type": "number", "exclusiveMinimum": 0},
            "s": {"type": "string", "minLength": 2, "maxLength": 3},
            "l": {"type": "array", "minItems": 1, "maxItems": 2}
        }});
        for (input, field) in [
            (json!({"mode": "c"}), "input.mode"),
            (json!({"n": 0}), "input.n"),
            (json!({"n": 6}), "input.n"),
            (json!({"x": 0}), "input.x"),
            (json!({"s": "a"}), "input.s"),
            (json!({"s": "abcd"}), "input.s"),
            (json!({"l": []}), "input.l"),
            (json!({"l": [1, 2, 3]}), "input.l"),
        ] {
            assert_eq!(fails(schema.clone(), input.clone()).field, field, "{input}");
        }
        assert!(
            check(
                &schema,
                &json!({"mode": "a", "n": 5, "x": 0.5, "s": "ab", "l": [1]})
            )
            .is_ok()
        );
    }

    #[test]
    fn any_of_needs_one_branch() {
        let schema = json!({"anyOf": [{"type": "string"}, {"type": "integer"}]});
        assert!(check(&schema, &json!("a")).is_ok());
        assert!(check(&schema, &json!(1)).is_ok());
        let err = fails(schema, json!(true));
        assert_eq!(err.field, "input");
        assert!(err.message.contains("2 allowed shapes"));
        let one_of = json!({"oneOf": [{"type": "string"}]});
        assert!(check(&one_of, &json!(1)).is_err());
    }

    #[test]
    fn other_keywords_are_ignored() {
        let schema =
            json!({"type": "string", "pattern": "^a", "format": "uri", "uniqueItems": true});
        assert!(check(&schema, &json!("b")).is_ok());
    }

    #[test]
    fn a_schema_without_keywords_accepts_anything() {
        assert!(check(&json!({}), &json!([1, "a"])).is_ok());
        assert!(check(&Value::Null, &json!(1)).is_ok());
    }

    /// The smallest input a schema accepts, built from the schema alone as a script would.
    fn minimal(schema: &Value) -> Value {
        let Some(schema) = schema.as_object() else {
            return json!("x");
        };
        for key in ["anyOf", "oneOf"] {
            if let Some(first) = schema
                .get(key)
                .and_then(Value::as_array)
                .and_then(|b| b.first())
            {
                return minimal(first);
            }
        }
        if let Some(first) = schema
            .get("enum")
            .and_then(Value::as_array)
            .and_then(|e| e.first())
        {
            return first.clone();
        }
        let ty = match schema.get("type") {
            Some(Value::String(t)) => t.as_str(),
            Some(Value::Array(list)) => list
                .iter()
                .filter_map(Value::as_str)
                .find(|t| *t != "null")
                .unwrap_or("null"),
            _ if schema.contains_key("properties") => "object",
            _ => "string",
        };
        match ty {
            "object" => {
                let props = schema.get("properties").and_then(Value::as_object);
                let mut object = serde_json::Map::new();
                for name in schema
                    .get("required")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    let sub = props.and_then(|p| p.get(name)).unwrap_or(&Value::Null);
                    object.insert(name.to_string(), minimal(sub));
                }
                Value::Object(object)
            }
            "array" => {
                let count = schema.get("minItems").and_then(Value::as_u64).unwrap_or(0);
                let item = schema
                    .get("items")
                    .map(minimal)
                    .unwrap_or_else(|| json!("x"));
                Value::Array((0..count).map(|_| item.clone()).collect())
            }
            "integer" | "number" => {
                let min = schema.get("minimum").and_then(Value::as_f64);
                let above = schema.get("exclusiveMinimum").and_then(Value::as_f64);
                let value = match (min, above) {
                    (Some(m), _) => m,
                    (None, Some(a)) => a + 1.0,
                    (None, None) => 0.0,
                };
                json!(value as i64)
            }
            "boolean" => json!(false),
            "null" => Value::Null,
            _ => {
                let length = schema.get("minLength").and_then(Value::as_u64).unwrap_or(1);
                json!("x".repeat(length as usize))
            }
        }
    }

    /// Every tool a file's agent gets, and so every tool `margin tools` shows: a request built from
    /// the `input_schema` that `tools` prints passes the check `call` runs.
    #[test]
    fn a_request_built_from_the_schema_passes_for_every_tool() {
        use std::sync::Arc;

        use crate::document::MemoryDocument;
        use crate::tools::{EditorTools, FilteredTools, TextDocumentTools, ToolError};

        struct Listed(Vec<Value>);
        impl EditorTools for Listed {
            fn tools(&self) -> Vec<Value> {
                self.0.clone()
            }
            fn call(&self, _name: &str, _args: Value) -> Result<Value, ToolError> {
                Ok(Value::Null)
            }
        }

        let mut sets: Vec<(String, Arc<dyn EditorTools>)> = vec![(
            "text".to_string(),
            Arc::new(TextDocumentTools::new(
                Arc::new(MemoryDocument::new("a\n")),
                "notes.md",
            )),
        )];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions");
        for entry in std::fs::read_dir(&root).unwrap() {
            let file = entry.unwrap().path().join("tools.json");
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            let parsed: Value = serde_json::from_str(&text).unwrap();
            let tools = parsed["tools"].as_array().cloned().unwrap();
            sets.push((file.display().to_string(), Arc::new(Listed(tools))));
        }
        assert!(
            sets.len() >= 6,
            "the extensions' tools.json files were not found"
        );
        let mut checked = 0;
        for (label, inner) in sets {
            let filtered = FilteredTools::new(inner, "/doc");
            for tool in filtered.visible_tools() {
                let name = tool["name"].as_str().unwrap();
                let schema = &tool["inputSchema"];
                let input = minimal(schema);
                check(schema, &input).unwrap_or_else(|err| {
                    panic!("{label}: {name} rejects {input}: {err}");
                });
                checked += 1;
            }
        }
        assert!(checked > 100, "only {checked} tools were checked");
    }
}
