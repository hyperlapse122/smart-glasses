use even_protocol::{
    g2::services as svc,
    proto::fields::{Reader, Scalar::*, Writer},
};
use serde_json::json;
#[test]
fn writer_implicit_and_explicit_fields() {
    let mut w = Writer::default();
    for v in [
        Int(0),
        Bool(false),
        Text(""),
        Bytes(&[]),
        Double(0.),
        Float(0.),
        Packed(&[]),
    ] {
        w.put(1, v, false).unwrap();
    }
    assert!(w.finish().is_empty());
    let mut w = Writer::default();
    for (i, v) in [
        Int(0),
        Int(-20),
        Bool(false),
        Text("안녕"),
        Bytes(&[]),
        Double(1.5),
        Float(-2.25),
        Fixed64(-123),
        Packed(&[1, -2, 300]),
    ]
    .into_iter()
    .enumerate()
    {
        w.put(i as u32 + 1, v, true).unwrap();
    }
    let r = Reader::new(&w.finish());
    assert_eq!(r.int(1), Some(0));
    assert_eq!(r.int(2), Some(-20));
    assert_eq!(r.boolean(3), Some(false));
    assert_eq!(r.text(4).as_deref(), Some("안녕"));
    assert_eq!(r.bytes(4).unwrap().len(), 6);
    assert!(r.has(5));
    assert!(r.bytes(5).unwrap().is_empty());
    assert_eq!(r.double(6), Some(1.5));
    assert_eq!(r.float(7), Some(-2.25));
    assert_eq!(r.fixed64(8), Some(-123));
    assert_eq!(r.ints(9), [1, -2, 300]);
}
#[test]
fn repetitions_keep_order_singular_uses_last() {
    let mut w = Writer::default();
    for (tag, v) in [
        (10, Int(1)),
        (10, Int(-2)),
        (10, Packed(&[3, -4])),
        (11, Text("one")),
        (11, Text("two")),
        (12, Bytes(&[8, 7])),
        (12, Bytes(&[8, 8])),
        (13, Double(1.25)),
        (13, Double(-2.5)),
        (14, Fixed64(-123)),
    ] {
        w.put(tag, v, true).unwrap();
    }
    let r = Reader::new(&w.finish());
    assert_eq!(r.ints(10), [1, -2, 3, -4]);
    assert_eq!(r.strings(11), ["one", "two"]);
    assert_eq!(r.text(11).as_deref(), Some("two"));
    assert_eq!(
        r.messages(12)
            .iter()
            .map(|v| v.int(1).unwrap())
            .collect::<Vec<_>>(),
        [7, 8]
    );
    assert_eq!(r.message(12).unwrap().int(1), Some(8));
    assert_eq!(r.doubles(13), [1.25, -2.5]);
    assert_eq!(r.double(13), Some(-2.5));
    assert_eq!(r.fixed64(14), Some(-123));
}
#[test]
fn diagnostic_reader_preserves_only_complete_fields() {
    for tail in [
        vec![0x10, 0x80],
        vec![0x12, 5, 42],
        vec![0x0b],
        vec![0x11, 1],
        vec![0x15, 0],
    ] {
        let r = Reader::new(&[vec![8, 1], tail].concat());
        assert_eq!(r.int(1), Some(1));
        assert!(!r.has(2));
        assert_eq!(r.len(), 1);
        assert_eq!(r.consumed, 2);
    }
    assert!(Reader::new(&[0]).is_empty());
    assert_eq!(Reader::new(&[42, 2, 1, 128]).ints(5), [1]);
    assert!(Reader::with_length(&[1], 2).is_err());
}
#[test]
fn gesture_control_list() {
    let payload = svc::g2setting_info_for_app(
        1,
        &svc::G2SettingInfo {
            gestures: Some(json!([[1, 2, 3], [4, 5, 6]])),
            ..Default::default()
        },
    );
    let list = Reader::new(&payload).message(10).unwrap().messages(1);
    assert_eq!(
        list.iter()
            .map(|item| [1, 2, 3].map(|n| item.int(n).unwrap()))
            .collect::<Vec<_>>(),
        [[1, 2, 3], [4, 5, 6]]
    );
}
