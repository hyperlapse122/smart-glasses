//! Compact debug JSON with signed 64-bit integers and JVM real-number text.

use std::collections::HashMap;
use std::fmt::{self, Write};

use crate::numeric::{format_int64, format_java_double, parse_int64};

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Integer(i64),
    Real(f64),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Self> {
        let Self::Object(entries) = self else {
            return None;
        };
        entries
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(String);

impl fmt::Display for ParseError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}

/// Parses UTF-8 text, with a limit of 256 nested containers.
///
/// Unicode escapes must decode to scalar values, including paired UTF-16
/// surrogate escapes for supplementary characters.
pub fn parse(source: &str) -> Result<Value, ParseError> {
    let mut parser = Parser {
        source,
        rest: source,
    };
    let value = parser.value(0)?;
    parser.skip_whitespace();
    if !parser.rest.is_empty() {
        return Err(parser.error_at("trailing data"));
    }
    Ok(value)
}

pub fn stringify(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value);
    out
}

fn write_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        Value::Integer(value) => out.push_str(&format_int64(*value)),
        Value::Real(value) if value.is_finite() => out.push_str(&format_java_double(*value)),
        Value::Real(_) => out.push_str("null"),
        Value::String(value) => write_string(out, value),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_value(out, item);
            }
            out.push(']');
        }
        Value::Object(entries) => {
            out.push('{');
            for (index, (key, item)) in entries.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(out, key);
                out.push(':');
                write_value(out, item);
            }
            out.push('}');
        }
    }
}

fn write_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch < ' ' => write!(out, "\\u{:04x}", u32::from(ch)).unwrap(),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

struct Parser<'a> {
    source: &'a str,
    rest: &'a str,
}

impl Parser<'_> {
    fn error_at(&self, message: &str) -> ParseError {
        let prefix = &self.source[..self.source.len() - self.rest.len()];
        let position = prefix.encode_utf16().count();
        ParseError(format!("{message} at {position}"))
    }

    fn skip_whitespace(&mut self) {
        self.rest = self.rest.trim_start_matches([' ', '\n', '\r', '\t']);
    }

    fn take(&mut self, prefix: char) -> bool {
        if let Some(rest) = self.rest.strip_prefix(prefix) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, prefix: char) -> Result<(), ParseError> {
        if self.take(prefix) {
            Ok(())
        } else {
            Err(self.error_at(&format!("expected '{prefix}'")))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, ParseError> {
        self.skip_whitespace();
        match self.rest.chars().next() {
            // Bound recursive parsing and destruction of wire-provided values.
            Some('{' | '[') if depth >= 256 => Err(self.error_at("nesting limit exceeded")),
            Some('{') => self.object(depth),
            Some('[') => self.array(depth),
            Some('"') => self.string().map(Value::String),
            Some('t') => self.literal("true", Value::Bool(true)),
            Some('f') => self.literal("false", Value::Bool(false)),
            Some('n') => self.literal("null", Value::Null),
            Some('-' | '0'..='9') => self.number(),
            Some(ch) => Err(self.error_at(&format!("unexpected '{ch}'"))),
            None => Err(ParseError("unexpected end of input".into())),
        }
    }

    fn literal(&mut self, word: &str, value: Value) -> Result<Value, ParseError> {
        self.rest = self
            .rest
            .strip_prefix(word)
            .ok_or_else(|| self.error_at("invalid literal"))?;
        Ok(value)
    }

    fn object(&mut self, depth: usize) -> Result<Value, ParseError> {
        self.expect('{')?;
        self.skip_whitespace();
        if self.take('}') {
            return Ok(Value::Object(Vec::new()));
        }
        let mut entries = Vec::<(String, Value)>::new();
        let mut indices = HashMap::<String, usize>::new();
        loop {
            self.skip_whitespace();
            if !self.rest.starts_with('"') {
                return Err(self.error_at("expected string key"));
            }
            let key = self.string()?;
            self.skip_whitespace();
            self.expect(':')?;
            let value = self.value(depth + 1)?;
            if let Some(&index) = indices.get(&key) {
                entries[index].1 = value;
            } else {
                indices.insert(key.clone(), entries.len());
                entries.push((key, value));
            }
            self.skip_whitespace();
            if self.take('}') {
                entries.sort_by_key(|(key, _)| object_index(key));
                return Ok(Value::Object(entries));
            }
            if !self.take(',') {
                return Err(self.error_at("expected ',' or '}'"));
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, ParseError> {
        self.expect('[')?;
        self.skip_whitespace();
        let mut values = Vec::new();
        if self.take(']') {
            return Ok(Value::Array(values));
        }
        loop {
            values.push(self.value(depth + 1)?);
            self.skip_whitespace();
            if self.take(']') {
                return Ok(Value::Array(values));
            }
            if !self.take(',') {
                return Err(self.error_at("expected ',' or ']'"));
            }
        }
    }

    fn string(&mut self) -> Result<String, ParseError> {
        self.expect('"')?;
        let mut value = String::new();
        while let Some(ch) = self.next_char() {
            match ch {
                '"' => return Ok(value),
                '\\' => value.push(match self.next_char() {
                    Some(ch @ ('"' | '\\' | '/')) => ch,
                    Some('b') => '\u{8}',
                    Some('f') => '\u{c}',
                    Some('n') => '\n',
                    Some('r') => '\r',
                    Some('t') => '\t',
                    Some('u') => self.unicode_escape()?,
                    Some(ch) => return Err(ParseError(format!("bad escape '\\{ch}'"))),
                    None => return Err(ParseError("unterminated escape".into())),
                }),
                ch => value.push(ch),
            }
        }
        Err(ParseError("unterminated string".into()))
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.rest.chars().next()?;
        self.rest = &self.rest[ch.len_utf8()..];
        Some(ch)
    }

    fn hex_code_unit(&mut self) -> Result<u16, ParseError> {
        let hex = self
            .rest
            .get(..4)
            .filter(|hex| hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| ParseError("bad unicode escape".into()))?;
        self.rest = &self.rest[4..];
        Ok(u16::from_str_radix(hex, 16).unwrap())
    }

    fn unicode_escape(&mut self) -> Result<char, ParseError> {
        let first = self.hex_code_unit()?;
        if let Some(ch) = char::from_u32(first.into()) {
            return Ok(ch);
        }
        if let 0xd800..=0xdbff = first
            && let Some(rest) = self.rest.strip_prefix("\\u")
        {
            self.rest = rest;
            let second = self.hex_code_unit()?;
            if let 0xdc00..=0xdfff = second {
                let point =
                    0x10000 + (u32::from(first - 0xd800) << 10) + u32::from(second - 0xdc00);
                return Ok(char::from_u32(point).unwrap());
            }
        }
        Err(ParseError("unpaired unicode surrogate".into()))
    }

    fn number(&mut self) -> Result<Value, ParseError> {
        let start = self.rest;
        self.take('-');
        self.scan_digits();
        let fraction = self.take('.');
        if fraction {
            self.scan_digits();
        }
        let exponent = self.take('e') || self.take('E');
        if exponent {
            if !self.take('+') {
                self.take('-');
            }
            self.scan_digits();
        }
        let token = &start[..start.len() - self.rest.len()];
        let value = if fraction || exponent {
            token.parse::<f64>().ok().map(Value::Real)
        } else {
            parse_int64(token).map(Value::Integer)
        };
        value.ok_or_else(|| ParseError(format!("bad number '{token}'")))
    }

    fn scan_digits(&mut self) {
        self.rest = self.rest.trim_start_matches(|ch: char| ch.is_ascii_digit());
    }
}

// Source object keys that are array indices enumerate first, in numeric order.
fn object_index(key: &str) -> u32 {
    if !key.starts_with(|ch: char| ch.is_ascii_digit()) || (key.len() > 1 && key.starts_with('0')) {
        return u32::MAX;
    }
    key.parse().unwrap_or(u32::MAX)
}
