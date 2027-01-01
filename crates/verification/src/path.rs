use std::fmt;

use serde_json::Value;

use crate::model::PathResolution;

/// Path grammar/capabilities explicitly selected by each entry point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathCapability {
    /// Desktop legacy single-field grammar: optional `$`, single value only,
    /// dot/bracket notation supports keys and array indexes; `$` means root.
    LegacySingleField,
    /// CLI/MCP JSONPath grammar: `$` is required and `[*]` is supported.
    CliJsonPath,
    /// Strict single explicit path for future formats: `$` required, no wildcard.
    StrictSingleField,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathSegment {
    Key(String),
    Index(usize),
    Wildcard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathError(pub String);

impl fmt::Display for PathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for PathError {}

impl PathCapability {
    pub fn parse(self, path: &str) -> Result<Vec<PathSegment>, PathError> {
        match self {
            Self::LegacySingleField => parse_single_field(path, false),
            Self::StrictSingleField => parse_single_field(path, true),
            Self::CliJsonPath => parse_json_path(path),
        }
    }
}

pub fn validate_path(path: &str, capability: PathCapability) -> Result<(), PathError> {
    capability.parse(path).map(|_| ())
}

/// Resolve a JSON path and preserve match cardinality.
///
/// A syntactically invalid path is an input error (not Missing). A valid path
/// that does not resolve yields `Missing`; two or more matches yield
/// `Multiple` even when the path contains no wildcard.
pub fn resolve_json_path(
    root: &Value,
    path: &str,
    capability: PathCapability,
) -> Result<PathResolution, PathError> {
    let segments = capability.parse(path)?;
    let mut matches = Vec::new();
    collect_matches(root, &segments, &mut matches);
    Ok(match matches.len() {
        0 => PathResolution::Missing,
        1 => PathResolution::Single(matches[0].clone()),
        count => PathResolution::Multiple {
            count,
            values: matches.into_iter().cloned().collect(),
        },
    })
}

/// Match an already-parsed path against a JSON value, returning borrowed
/// matches in traversal order. This lets size-bounded callers reuse the same
/// parser/cardinality semantics without cloning values.
pub fn match_path_segments<'a>(root: &'a Value, segments: &[PathSegment]) -> Vec<&'a Value> {
    let mut matches = Vec::new();
    collect_matches(root, segments, &mut matches);
    matches
}

fn collect_matches<'a>(value: &'a Value, segments: &[PathSegment], out: &mut Vec<&'a Value>) {
    let Some((segment, rest)) = segments.split_first() else {
        out.push(value);
        return;
    };
    match (segment, value) {
        (PathSegment::Key(key), Value::Object(object)) => {
            if let Some(child) = object.get(key) {
                collect_matches(child, rest, out);
            }
        }
        (PathSegment::Index(index), Value::Array(items)) => {
            if let Some(child) = items.get(*index) {
                collect_matches(child, rest, out);
            }
        }
        (PathSegment::Wildcard, Value::Array(items)) => {
            for child in items {
                collect_matches(child, rest, out);
            }
        }
        (PathSegment::Wildcard, Value::Object(object)) => {
            for child in object.values() {
                collect_matches(child, rest, out);
            }
        }
        _ => {}
    }
}

/// Legacy desktop single-field parser, matching the Rewrite field grammar.
fn parse_single_field(path: &str, require_dollar: bool) -> Result<Vec<PathSegment>, PathError> {
    let mut normalized = path.trim();
    if normalized == "$" {
        return Ok(Vec::new());
    }
    if require_dollar && !normalized.starts_with('$') {
        return Err(PathError(format!("JSON path must start with $: '{path}'")));
    }
    if let Some(stripped) = normalized.strip_prefix("$.") {
        normalized = stripped;
    } else if let Some(stripped) = normalized.strip_prefix('$') {
        normalized = stripped.strip_prefix('.').unwrap_or(stripped);
    }
    if normalized.is_empty() {
        return Err(PathError(format!("body field path '{path}' is empty")));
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
                        return Err(PathError(format!(
                            "body field path '{path}' contains an empty segment"
                        )));
                    }
                    index += 1;
                    continue;
                }
                segments.push(PathSegment::Key(std::mem::take(&mut key)));
                index += 1;
            }
            '[' => {
                if !key.is_empty() {
                    segments.push(PathSegment::Key(std::mem::take(&mut key)));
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
                                PathError("body field path contains an invalid escape".to_string())
                            })?);
                            index += 1;
                        } else {
                            property.push(character);
                        }
                    }
                    if chars.get(index) != Some(&']') {
                        return Err(PathError(
                            "body field path contains an invalid quoted property".to_string(),
                        ));
                    }
                    segments.push(PathSegment::Key(property));
                    index += 1;
                    continue;
                }
                let start = index;
                while index < chars.len() && chars[index] != ']' {
                    index += 1;
                }
                if index >= chars.len() || start == index {
                    return Err(PathError(format!(
                        "body field path '{path}' contains an invalid array index"
                    )));
                }
                let raw_index: String = chars[start..index].iter().collect();
                let array_index = raw_index.parse::<usize>().map_err(|_| {
                    PathError(format!(
                        "body field path '{path}' contains a non-numeric array index"
                    ))
                })?;
                segments.push(PathSegment::Index(array_index));
                index += 1;
            }
            ']' => {
                return Err(PathError(format!(
                    "body field path '{path}' contains an unmatched ']'"
                )));
            }
            character => {
                key.push(character);
                index += 1;
            }
        }
    }

    if !key.is_empty() {
        segments.push(PathSegment::Key(key));
    }
    if segments.is_empty() {
        return Err(PathError(format!("body field path '{path}' is empty")));
    }
    Ok(segments)
}

/// CLI/MCP JSONPath parser, preserving the existing accepted grammar and
/// error messages.
fn parse_json_path(path: &str) -> Result<Vec<PathSegment>, PathError> {
    let path = path.trim();
    if !path.starts_with('$') {
        return Err(PathError("JSON path must start with $.".to_string()));
    }
    let mut segments = Vec::new();
    let bytes = path.as_bytes();
    let mut position = 1;
    while position < path.len() {
        match bytes[position] {
            b'.' => {
                position += 1;
                let key_start = position;
                while position < path.len() && bytes[position] != b'.' && bytes[position] != b'[' {
                    position += 1;
                }
                if key_start == position {
                    return Err(PathError(
                        "JSON path contains an empty property segment.".to_string(),
                    ));
                }
                let key = &path[key_start..position];
                if key.chars().any(char::is_control) {
                    return Err(PathError(
                        "JSON path property contains a control character.".to_string(),
                    ));
                }
                segments.push(PathSegment::Key(key.to_string()));
            }
            b'[' => {
                let (segment, next_position) = parse_bracket_segment(path, position)?;
                segments.push(segment);
                position = next_position;
            }
            _ => {
                return Err(PathError(
                    "JSON path must use dot or bracket notation, for example $.key or $['key']."
                        .to_string(),
                ));
            }
        }
    }
    Ok(segments)
}

fn parse_bracket_segment(path: &str, open: usize) -> Result<(PathSegment, usize), PathError> {
    let inner_start = open + 1;
    if inner_start >= path.len() {
        return Err(PathError("JSON path is missing a closing ].".to_string()));
    }
    if path[inner_start..].starts_with('*') {
        let close = inner_start + 1;
        if path.as_bytes().get(close) != Some(&b']') {
            return Err(PathError("Invalid wildcard JSON path segment.".to_string()));
        }
        return Ok((PathSegment::Wildcard, close + 1));
    }
    if let Some(quote) = path[inner_start..]
        .chars()
        .next()
        .filter(|value| matches!(value, '\'' | '"'))
    {
        let mut output = String::new();
        let mut escaped = false;
        let content_start = inner_start + quote.len_utf8();
        for (offset, character) in path[content_start..].char_indices() {
            if escaped {
                output.push(character);
                escaped = false;
                continue;
            }
            if character == '\\' {
                escaped = true;
                continue;
            }
            if character == quote {
                let close = content_start + offset + character.len_utf8();
                if path.as_bytes().get(close) != Some(&b']') {
                    return Err(PathError(
                        "Quoted JSON path property must be followed by ].".to_string(),
                    ));
                }
                return Ok((PathSegment::Key(output), close + 1));
            }
            output.push(character);
        }
        return Err(PathError(
            "JSON path contains an unterminated quoted property.".to_string(),
        ));
    }
    let closing = path[inner_start..]
        .find(']')
        .ok_or_else(|| PathError("JSON path is missing a closing ].".to_string()))?;
    let closing = inner_start + closing;
    let item = &path[inner_start..closing];
    if item.is_empty() || !item.chars().all(|character| character.is_ascii_digit()) {
        return Err(PathError(
            "Bracket JSON path segment must be an array index or *.".to_string(),
        ));
    }
    let index = item
        .parse::<usize>()
        .map_err(|_| PathError("JSON path array index is too large.".to_string()))?;
    Ok((PathSegment::Index(index), closing + 1))
}
