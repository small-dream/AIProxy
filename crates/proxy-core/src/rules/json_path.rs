use super::types::RewriteBodyFieldPayload;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JsonPathSegment {
    Index(usize),
    Key(String),
}

pub(crate) fn parse_json_field_path(path: &str) -> Result<Vec<JsonPathSegment>, String> {
    let mut normalized = path.trim();
    if normalized == "$" {
        return Err("body field path must point to a JSON field".to_string());
    }
    if let Some(stripped) = normalized.strip_prefix("$.") {
        normalized = stripped;
    } else if let Some(stripped) = normalized.strip_prefix('$') {
        normalized = stripped.strip_prefix('.').unwrap_or(stripped);
    }

    if normalized.is_empty() {
        return Err("body field path is empty".to_string());
    }

    let chars: Vec<char> = normalized.chars().collect();
    let mut segments = Vec::new();
    let mut key = String::new();
    let mut index = 0;

    while index < chars.len() {
        match chars[index] {
            '.' => {
                if key.is_empty() {
                    if segments.is_empty() || index + 1 >= chars.len() || chars[index + 1] == '.' {
                        return Err(format!(
                            "body field path '{path}' contains an empty segment"
                        ));
                    }
                    index += 1;
                    continue;
                }
                segments.push(JsonPathSegment::Key(std::mem::take(&mut key)));
                index += 1;
            }
            '[' => {
                if !key.is_empty() {
                    segments.push(JsonPathSegment::Key(std::mem::take(&mut key)));
                }
                index += 1;
                if let Some(quote @ ('\'' | '"')) = chars.get(index).copied() {
                    index += 1;
                    let mut property = String::new();
                    while let Some(character) = chars.get(index).copied() {
                        index += 1;
                        if character == quote {
                            break;
                        }
                        if character == '\\' {
                            property.push(*chars.get(index).ok_or_else(|| {
                                "body field path contains an invalid escape".to_string()
                            })?);
                            index += 1;
                        } else {
                            property.push(character);
                        }
                    }
                    if chars.get(index) != Some(&']') {
                        return Err("body field path contains an invalid quoted property".into());
                    }
                    segments.push(JsonPathSegment::Key(property));
                    index += 1;
                    continue;
                }
                let start = index;
                while index < chars.len() && chars[index] != ']' {
                    index += 1;
                }
                if index >= chars.len() || start == index {
                    return Err(format!(
                        "body field path '{path}' contains an invalid array index"
                    ));
                }
                let raw_index: String = chars[start..index].iter().collect();
                let array_index = raw_index.parse::<usize>().map_err(|_| {
                    format!("body field path '{path}' contains a non-numeric array index")
                })?;
                segments.push(JsonPathSegment::Index(array_index));
                index += 1;
            }
            ']' => {
                return Err(format!(
                    "body field path '{path}' contains an unmatched ']'"
                ))
            }
            c => {
                key.push(c);
                index += 1;
            }
        }
    }

    if !key.is_empty() {
        segments.push(JsonPathSegment::Key(key));
    }
    if segments.is_empty() {
        return Err("body field path is empty".to_string());
    }

    Ok(segments)
}

pub fn validate_json_field_path(path: &str) -> Result<(), String> {
    parse_json_field_path(path).map(|_| ())
}

/// Whether two single-field paths address the same field or one is a parent of
/// the other. Session patches reject overlapping targets so one edit cannot
/// invalidate another.
pub fn json_field_paths_overlap(left: &str, right: &str) -> Result<bool, String> {
    let left = parse_json_field_path(left)?;
    let right = parse_json_field_path(right)?;
    let (shorter, longer) = if left.len() <= right.len() {
        (&left, &right)
    } else {
        (&right, &left)
    };
    Ok(longer.starts_with(shorter.as_slice()))
}

/// Look up the same single-field path used by Rewrite.
pub fn read_json_field<'a>(
    root: &'a serde_json::Value,
    path: &str,
) -> Option<&'a serde_json::Value> {
    let segments = parse_json_field_path(path).ok()?;
    get_json_path_value(root, &segments)
}

pub(crate) fn json_value_preview(value: &serde_json::Value) -> Option<String> {
    serde_json::to_string(value).ok()
}

pub(crate) fn get_json_path_value<'a>(
    root: &'a serde_json::Value,
    segments: &[JsonPathSegment],
) -> Option<&'a serde_json::Value> {
    let mut current = root;
    for segment in segments {
        match segment {
            JsonPathSegment::Key(key) => current = current.as_object()?.get(key)?,
            JsonPathSegment::Index(index) => current = current.as_array()?.get(*index)?,
        }
    }
    Some(current)
}

pub(crate) fn coerce_body_field_value(
    field: &RewriteBodyFieldPayload,
) -> Result<serde_json::Value, String> {
    let raw_value = field.value.as_deref().unwrap_or_default();
    match field
        .value_type
        .as_deref()
        .unwrap_or("string")
        .to_ascii_lowercase()
        .as_str()
    {
        "boolean" => raw_value
            .parse::<bool>()
            .map(serde_json::Value::Bool)
            .map_err(|_| format!("body field '{}' requires a boolean value", field.path)),
        "json" => serde_json::from_str(raw_value)
            .map_err(|error| format!("body field '{}' contains invalid JSON: {error}", field.path)),
        "null" => Ok(serde_json::Value::Null),
        "number" => {
            let number = raw_value
                .parse::<f64>()
                .map_err(|_| format!("body field '{}' requires a numeric value", field.path))?;
            serde_json::Number::from_f64(number)
                .map(serde_json::Value::Number)
                .ok_or_else(|| {
                    format!(
                        "body field '{}' requires a finite numeric value",
                        field.path
                    )
                })
        }
        "string" => Ok(serde_json::Value::String(raw_value.to_string())),
        other => Err(format!(
            "body field '{}' uses unsupported value type '{other}'",
            field.path
        )),
    }
}

/// Human-readable JSON type name for error messages.
fn type_label(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

pub(crate) fn set_json_path_value(
    root: &mut serde_json::Value,
    segments: &[JsonPathSegment],
    value: serde_json::Value,
) -> Result<(), String> {
    let Some((last, parents)) = segments.split_last() else {
        return Err("body field path is empty".to_string());
    };
    let mut current = root;

    for segment in parents {
        match segment {
            JsonPathSegment::Key(key) => {
                // Only auto-create a container when the slot is `Null` (or
                // absent). Overwriting an existing non-object scalar would
                // silently destroy data — refuse instead, mirroring the Index
                // branch which returns `Err` for a non-array parent.
                match current {
                    serde_json::Value::Null => {
                        *current = serde_json::Value::Object(serde_json::Map::new());
                    }
                    serde_json::Value::Object(_) => {}
                    other => {
                        return Err(format!(
                            "body field path expects an object but found {}",
                            type_label(other)
                        ));
                    }
                }
                let object = current
                    .as_object_mut()
                    .expect("object was just initialized");
                current = object
                    .entry(key.clone())
                    .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
            }
            JsonPathSegment::Index(index) => {
                let array = current
                    .as_array_mut()
                    .ok_or_else(|| format!("body field path expects an array at index {index}"))?;
                current = array.get_mut(*index).ok_or_else(|| {
                    format!("body field path array index {index} is out of range")
                })?;
            }
        }
    }

    match last {
        JsonPathSegment::Key(key) => {
            // Same scalar-protection as the parent branch: refuse to overwrite
            // an existing non-object value, only auto-create when the slot is
            // `Null` or (via insert) absent.
            match current {
                serde_json::Value::Null => {
                    *current = serde_json::Value::Object(serde_json::Map::new());
                }
                serde_json::Value::Object(_) => {}
                other => {
                    return Err(format!(
                        "body field path expects an object but found {}",
                        type_label(other)
                    ));
                }
            }
            let object = current
                .as_object_mut()
                .expect("object was just initialized");
            object.insert(key.clone(), value);
            Ok(())
        }
        JsonPathSegment::Index(index) => {
            let array = current
                .as_array_mut()
                .ok_or_else(|| format!("body field path expects an array at index {index}"))?;
            if *index == array.len() {
                array.push(value);
                Ok(())
            } else {
                let slot = array.get_mut(*index).ok_or_else(|| {
                    format!("body field path array index {index} is out of range")
                })?;
                *slot = value;
                Ok(())
            }
        }
    }
}

/// Apply a supported JSON path expression (`data.items[0].id`) to a JSON value.
/// Replay uses the same path grammar as response-body rewrite fields so Agents
/// do not need to learn a second addressing syntax.
pub fn set_json_path_from_str(
    root: &mut serde_json::Value,
    path: &str,
    value: serde_json::Value,
) -> Result<(), String> {
    let segments = parse_json_field_path(path)?;
    set_json_path_value(root, &segments, value)
}

pub(crate) fn remove_json_path_value(
    root: &mut serde_json::Value,
    segments: &[JsonPathSegment],
) -> Result<(), String> {
    let Some((last, parents)) = segments.split_last() else {
        return Err("body field path is empty".to_string());
    };
    let mut current = root;

    for segment in parents {
        match segment {
            JsonPathSegment::Key(key) => {
                current = current
                    .as_object_mut()
                    .and_then(|object| object.get_mut(key))
                    .ok_or_else(|| format!("body field path parent '{key}' does not exist"))?;
            }
            JsonPathSegment::Index(index) => {
                current = current
                    .as_array_mut()
                    .and_then(|array| array.get_mut(*index))
                    .ok_or_else(|| {
                        format!("body field path array index {index} is out of range")
                    })?;
            }
        }
    }

    match last {
        JsonPathSegment::Key(key) => {
            current
                .as_object_mut()
                .ok_or_else(|| format!("body field path parent for '{key}' is not an object"))?
                .remove(key);
            Ok(())
        }
        JsonPathSegment::Index(index) => {
            let array = current.as_array_mut().ok_or_else(|| {
                format!("body field path parent for index {index} is not an array")
            })?;
            if *index < array.len() {
                array.remove(*index);
                Ok(())
            } else {
                Err(format!(
                    "body field path array index {index} is out of range"
                ))
            }
        }
    }
}
