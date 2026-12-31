use even_protocol::mini_json::{Value, parse, stringify};
use even_protocol::numeric::{
    FixedDecimalError, INT64_MAX, INT64_MIN, double_to_int, format_fixed_decimal, format_int64,
    format_java_double, int64_from_safe_number, int64_to_safe_number, parse_int64, round_to_int,
};

#[test]
fn java_double_common_real_text() {
    for (value, expected) in [
        (1.0, "1.0"),
        (-0.0, "-0.0"),
        (0.0, "0.0"),
        (2.5, "2.5"),
        (0.0001, "1.0E-4"),
        (0.001, "0.001"),
        (0.000999, "9.99E-4"),
        (1e21, "1.0E21"),
        (1e-7, "1.0E-7"),
        (9_999_999.0, "9999999.0"),
        (10_000_000.0, "1.0E7"),
        (1234567.5, "1234567.5"),
        (123456789.125, "1.23456789125E8"),
        (1.2345678901234567e20, "1.2345678901234567E20"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "Infinity"),
        (f64::NEG_INFINITY, "-Infinity"),
    ] {
        assert_eq!(format_java_double(value), expected);
    }
}

#[test]
fn java_double_exact_ieee754_boundaries() {
    for (bits, expected) in [
        (0x0000000000000001, "4.9E-324"),
        (0x8000000000000001, "-4.9E-324"),
        (0x0000000000000002, "9.9E-324"),
        (0x0000000000000003, "1.5E-323"),
        (0x000000000000000a, "4.9E-323"),
        (0x0000000000000100, "1.265E-321"),
        (0x0000000000010000, "3.2379E-319"),
        (0x0007ffffffffffff, "1.1125369292536E-308"),
        (0x0008000000000000, "1.1125369292536007E-308"),
        (0x000fffffffffffff, "2.225073858507201E-308"),
        (0x0010000000000000, "2.2250738585072014E-308"),
        (0x0010000000000001, "2.225073858507202E-308"),
        (0x3eb0c6f7a0b5ed8c, "9.999999999999997E-7"),
        (0x3eb0c6f7a0b5ed8d, "1.0E-6"),
        (0x3fefffffffffffff, "0.9999999999999999"),
        (0x3ff0000000000001, "1.0000000000000002"),
        (0x3f50624dd2f1a9fb, "9.999999999999998E-4"),
        (0x3f50624dd2f1a9fc, "0.001"),
        (0x3f50624dd2f1a9fd, "0.0010000000000000002"),
        (0x416312cfffffffff, "9999999.999999998"),
        (0x416312d000000000, "1.0E7"),
        (0x416312d000000001, "1.0000000000000002E7"),
        (0x433fffffffffffff, "9.007199254740991E15"),
        (0x4340000000000000, "9.007199254740992E15"),
        (0x444b1ae4d6e2ef50, "1.0E21"),
        (0x4480f0cf064dd592, "1.0E22"),
        (0x44b52d02c7e14af5, "9.999999999999997E22"),
        (0x44b52d02c7e14af6, "1.0E23"),
        (0x44b52d02c7e14af7, "1.0000000000000001E23"),
        (0x7fefffffffffffff, "1.7976931348623157E308"),
    ] {
        assert_eq!(
            format_java_double(f64::from_bits(bits)),
            expected,
            "bits {bits:x}"
        );
    }
}

#[test]
fn closest_short_decimal() {
    assert_eq!(format_java_double(0.1), "0.1");
    assert_eq!(format_java_double(2.675), "2.675");
    assert_eq!(format_java_double(36.15), "36.15");
    assert_eq!(
        format_java_double(f64::from_bits(0x36a0000000000000)),
        "1.401298464324817E-45"
    );
}

#[test]
fn fixed_decimal_including_negative_ties() {
    for (value, digits, expected) in [
        (36.15, 1, "36.2"),
        (2.675, 2, "2.68"),
        (-36.15, 1, "-36.2"),
        (-2.675, 2, "-2.68"),
        (1.005, 2, "1.01"),
        (2.5, 1, "2.5"),
        (-2.5, 1, "-2.5"),
        (1.25, 1, "1.3"),
        (-1.25, 1, "-1.3"),
        (0.05, 1, "0.1"),
        (-0.05, 1, "-0.1"),
        (9.999, 2, "10.00"),
        (-0.001, 2, "-0.00"),
        (-0.0, 2, "-0.00"),
        (36.96, 2, "36.96"),
        (97.4, 2, "97.40"),
    ] {
        assert_eq!(format_fixed_decimal(value, digits).unwrap(), expected);
    }
    for value in [f64::NAN, f64::INFINITY] {
        let error = format_fixed_decimal(value, 2).unwrap_err();
        assert_eq!(error, FixedDecimalError::NonFinite);
        assert!(error.to_string().contains("non-finite"));
    }
}

#[test]
fn saturating_int_conversion_and_rounding() {
    for (value, expected) in [
        (f64::NAN, 0),
        (1.9, 1),
        (-1.9, -1),
        (4e9, i32::MAX),
        (-4e9, i32::MIN),
    ] {
        assert_eq!(double_to_int(value), expected);
    }
    for (value, expected) in [
        (f64::NAN, 0),
        (0.5, 1),
        (-0.5, 0),
        (-1.5, -1),
        (1.5, 2),
        (4e9, i32::MAX),
        (-4e9, i32::MIN),
    ] {
        assert_eq!(round_to_int(value), expected);
    }
}

#[test]
fn int64_text_and_safe_conversions() {
    assert_eq!(parse_int64("+00042"), Some(42));
    assert_eq!(parse_int64("-0"), Some(0));
    for invalid in [
        "",
        "+",
        "1.0",
        "1e2",
        " 1",
        "1\n",
        "١",
        "9223372036854775808",
        "-9223372036854775809",
    ] {
        assert_eq!(parse_int64(invalid), None, "{invalid:?}");
    }
    for (value, expected) in [
        (INT64_MIN, "-9223372036854775808"),
        (INT64_MAX, "9223372036854775807"),
    ] {
        assert_eq!(format_int64(value), expected);
        assert_eq!(int64_to_safe_number(value), None);
    }
    let safe = 9_007_199_254_740_991;
    for value in [-safe, safe] {
        assert_eq!(int64_to_safe_number(value), Some(value as f64));
        assert_eq!(int64_from_safe_number(value as f64), Some(value));
    }
    for value in [-(safe + 1), safe + 1] {
        assert_eq!(int64_to_safe_number(value), None);
        assert_eq!(int64_from_safe_number(value as f64), None);
    }
    for invalid in [1.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(int64_from_safe_number(invalid), None);
    }
}

fn string(text: &str) -> Value {
    Value::String(text.into())
}

fn object(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
    )
}

#[test]
fn parses_bridge_request_with_nested_values() {
    let text = r#"{"id":7,"cmd":"connect","address":"AA:BB:CC:DD:EE:FF","enable":true,"nested":{"n":-3,"list":[1,2.5,null,"x"]}}"#;
    let parsed = parse(text).unwrap();
    assert_eq!(parsed.get("id"), Some(&Value::Integer(7)));
    assert_eq!(parsed.get("cmd"), Some(&string("connect")));
    assert_eq!(parsed.get("enable"), Some(&Value::Bool(true)));
    let nested = parsed.get("nested").unwrap();
    assert_eq!(nested.get("n"), Some(&Value::Integer(-3)));
    assert_eq!(
        nested.get("list"),
        Some(&Value::Array(vec![
            Value::Integer(1),
            Value::Real(2.5),
            Value::Null,
            string("x")
        ]))
    );
}

#[test]
fn stringify_escapes_and_round_trips() {
    let text = "line1\n\"quoted\"\\tab\tcafé";
    let list = Value::Array(vec![
        Value::Integer(1),
        Value::Integer(2),
        Value::Null,
        Value::Bool(false),
    ]);
    let original = object([
        ("id", Value::Integer(1)),
        ("ok", Value::Bool(true)),
        (
            "result",
            object([
                ("text", string(text)),
                ("list", list.clone()),
                ("empty", Value::Array(vec![])),
            ]),
        ),
    ]);
    let encoded = stringify(&original);
    let decoded = parse(&encoded).unwrap();
    assert_eq!(decoded.get("id"), Some(&Value::Integer(1)));
    assert_eq!(decoded.get("ok"), Some(&Value::Bool(true)));
    let result = decoded.get("result").unwrap();
    assert_eq!(result.get("text"), Some(&string(text)));
    assert_eq!(result.get("list"), Some(&list));
    assert!(stringify(&object([("x", Value::Real(f64::NAN))])).contains("null"));
}

#[test]
fn preserves_int64_beyond_the_safe_number_range() {
    assert_eq!(
        parse("9223372036854775807").unwrap(),
        Value::Integer(INT64_MAX)
    );
    assert_eq!(
        parse("-9223372036854775808").unwrap(),
        Value::Integer(INT64_MIN)
    );
    assert_eq!(
        parse("9007199254740991").unwrap(),
        Value::Integer(9_007_199_254_740_991)
    );
}

#[test]
fn preserves_real_number_text_in_exact_round_trips() {
    for (input, expected) in [
        ("1.0", "1.0"),
        ("-0.0", "-0.0"),
        ("1e+21", "1.0E21"),
        ("0.0001", "1.0E-4"),
        ("2.5", "2.5"),
        ("2.675", "2.675"),
        ("1234567.5", "1234567.5"),
        ("1e-7", "1.0E-7"),
    ] {
        assert_eq!(stringify(&parse(input).unwrap()), expected, "{input}");
    }
    assert_eq!(parse("2.5").unwrap(), Value::Real(2.5));
    assert_eq!(parse("0.0001").unwrap(), Value::Real(0.0001));
    assert!(matches!(parse("1.0").unwrap(), Value::Real(1.0)));
    assert_eq!(stringify(&Value::Real(1.0)), "1.0");
    assert_eq!(
        stringify(&object([
            ("half", Value::Real(2.5)),
            ("whole", Value::Integer(1))
        ])),
        r#"{"half":2.5,"whole":1}"#
    );
    assert_eq!(
        stringify(&object([
            ("x", Value::Real(f64::INFINITY)),
            ("y", Value::Real(f64::NEG_INFINITY)),
            ("z", Value::Real(f64::NAN))
        ])),
        r#"{"x":null,"y":null,"z":null}"#
    );
    assert_eq!(stringify(&Value::Real(f64::NAN)), "null");
}

#[test]
fn keeps_proto_as_an_ordinary_own_key() {
    let text = r#"{"__proto__":{"polluted":true},"safe":1}"#;
    let parsed = parse(text).unwrap();
    // Rust objects consist of owned key/value pairs and have no prototype chain.
    assert!(
        matches!(&parsed, Value::Object(entries) if entries.iter().any(|(key, _)| key == "__proto__"))
    );
    assert_eq!(
        parsed.get("__proto__").unwrap().get("polluted"),
        Some(&Value::Bool(true))
    );
    assert_eq!(object([]).get("polluted"), None);
    assert_eq!(stringify(&parsed), text);
    let nested = parse(r#"{"__proto__":null}"#).unwrap();
    assert!(
        matches!(&nested, Value::Object(entries) if entries.iter().any(|(key, _)| key == "__proto__"))
    );
    assert_eq!(nested.get("__proto__"), Some(&Value::Null));
}

#[test]
fn rejects_malformed_input() {
    for (text, expected) in [
        ("{bad}", "expected"),
        (r#"{"a":١}"#, "unexpected"),
        (r#"{"a":١.٠}"#, "unexpected"),
    ] {
        assert!(parse(text).unwrap_err().to_string().contains(expected));
    }
    assert_eq!(parse("null").unwrap(), Value::Null);
    assert_eq!(
        parse(r#"{"a":1}"#).unwrap(),
        object([("a", Value::Integer(1))])
    );
}

#[test]
fn mini_json_preserves_source_object_order_and_unicode_escapes() {
    let input = r#"{"name":"\ud83d\ude00\u0001","10":1,"2":2,"01":3,"10":4,"4294967295":5}"#;
    let expected = r#"{"2":2,"10":4,"name":"😀\u0001","01":3,"4294967295":5}"#;
    assert_eq!(stringify(&parse(input).unwrap()), expected);
    assert!(parse(r#""\ud800""#).is_err());
}
