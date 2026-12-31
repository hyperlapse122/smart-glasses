use even_protocol::{
    mobile::encode_hex,
    r1::{frame, phone},
};
use even_sdk::{
    decode_r1_activity_tail, decode_r1_system_info,
    gomore::{GoMoreFrame, GoMoreRawStore, GoMoreValue},
};

#[test]
fn padded_system_info_retains_original_data() {
    let mut payload = vec![0; 32];
    payload[..7].copy_from_slice(b"HW2.5.0");
    payload[16..23].copy_from_slice(b"SW2.5.1");
    payload.extend_from_slice(b"SN1234567890ABCD");
    let info = decode_r1_system_info(payload.clone(), false).unwrap();
    assert_eq!(info.hardware.as_deref(), Some("HW2.5.0"));
    assert_eq!(info.software.as_deref(), Some("SW2.5.1"));
    assert_eq!(info.serial.as_deref(), Some("SN1234567890ABCD"));
    assert_eq!(info.raw, encode_hex(&payload, ""));
    let empty = decode_r1_system_info(vec![], false).unwrap();
    assert_eq!(
        (empty.hardware, empty.software, empty.serial, empty.raw),
        (None, None, None, String::new())
    );
    let mut large = vec![0; 32768];
    large[..4].copy_from_slice(b"ABCD");
    let result = decode_r1_system_info(large, false).unwrap();
    assert_eq!(result.hardware.as_deref(), Some("ABCD"));
    assert_eq!(result.raw.len(), 65536);
}
#[test]
fn legacy_firmware_serial_and_health_tail() {
    let mut payload = [0; 34];
    payload[2..6].copy_from_slice(b"R1HW");
    payload[18..22].copy_from_slice(b"R1SW");
    let encode = |cmd, sub, data: &[u8], seq, flags| {
        frame::encode_legacy(cmd, sub, data, seq, flags, 1, &[1, 2, 3, 4]).unwrap()
    };
    let info = decode_r1_system_info(encode(2, 0x2c, &payload, 1, 3), true).unwrap();
    assert_eq!(info.hardware.as_deref(), Some("R1HW"));
    assert_eq!(info.software.as_deref(), Some("R1SW"));
    let info =
        decode_r1_system_info(encode(17, 0x85, b"xx SN1234567890ABCD yy", 2, 2), true).unwrap();
    assert_eq!(info.serial.as_deref(), Some("SN1234567890ABCD"));
    assert!(decode_r1_system_info(encode(2, 0x2c, &payload[..33], 1, 3), true).is_err());
    assert_eq!(decode_r1_activity_tail(vec![1, 0, 2, 1, 0xee]), [1, 258]);
    assert_eq!(frame::sub_name(1, 99), "sub#99");
    assert_eq!(frame::module_wire(5), 127);
    assert_eq!(frame::cmd_wire(11), 127);
    assert_eq!(
        phone::mac_bytes("11-22-33-44-55-66"),
        Some([0x11, 0x22, 0x33, 0x44, 0x55, 0x66])
    );
}
#[test]
fn raw_store_retains_newest_valid_records_and_seed() {
    let row = |epoch_ms| GoMoreFrame {
        epoch_ms,
        module_wire: 2,
        cmd_wire: 1,
        sub_wire: 2,
        status: 0,
        metric: "heartRate".into(),
        time: "00:00:00.000".into(),
        summary: "heartRate".into(),
        hex: "00".into(),
        values: vec![GoMoreValue {
            key: "bpm".into(),
            value: 60,
        }],
    };
    let store = GoMoreRawStore::new(String::new());
    for i in 1..=2001 {
        store.append(row(i)).unwrap();
    }
    assert_eq!(store.count().unwrap(), 2000);
    let recent = store.load(200).unwrap();
    assert_eq!(recent.len(), 200);
    assert_eq!((recent[0].epoch_ms, recent[199].epoch_ms), (1802, 2001));
    let raw = store.raw_tsv().unwrap();
    assert!(raw.starts_with("2\t"));
    let polluted = GoMoreRawStore::new(format!("# comment\nnot-a-frame\n{raw}"));
    assert_eq!(polluted.load(3000).unwrap().len(), 2000);
    let export = polluted.export_text().unwrap().unwrap();
    assert!(!export.contains("not-a-frame"));
    assert!(export.contains("\n2001\t2\t"));
    let seed = GoMoreRawStore::new(String::new());
    seed.append(row(7)).unwrap();
    let restored = GoMoreRawStore::new(seed.raw_tsv().unwrap());
    restored.append(row(8)).unwrap();
    assert_eq!(restored.count().unwrap(), 2);
    assert_eq!(restored.load(200).unwrap(), [row(7), row(8)]);
}
