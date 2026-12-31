//! Mobile DashboardExt layout files. The desktop research tool uses a separate
//! representation, and the digest depends on the exact order of encoded fields.
use super::{FRAGMENT, invalid};
use crate::{
    Field, Result, get_bytes, get_varint, parse_fields, put_bytes, put_int, read_varint, varint,
};
use even_protocol::{bytes::sha256_hex, mobile::decode_mobile_utf8};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct WatchfaceLayout {
    pub clock_type: u32,
    pub left_select: u32,
    pub right_select: u32,
    pub align_index: u32,
    pub date_en: u32,
    pub temperature_en: u32,
    pub world_clock_cnt: u32,
}
impl Default for WatchfaceLayout {
    fn default() -> Self {
        Self {
            clock_type: 0,
            left_select: 1,
            right_select: 4,
            align_index: 0,
            date_en: 1,
            temperature_en: 1,
            world_clock_cnt: 0,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct DashboardWidget {
    pub name: String,
    pub widget_position_index: u32,
    pub user_ext_index: u32,
    pub container_type: u32,
    pub mini: bool,
    pub layout_x: i32,
    pub layout_y: i32,
    pub layout_height: u32,
    pub layout_length: u32,
    pub icon_raw_data: Vec<u8>,
    pub setup_status: u32,
}
impl Default for DashboardWidget {
    fn default() -> Self {
        Self {
            name: "Custom widget".into(),
            widget_position_index: 0,
            user_ext_index: 0,
            container_type: 0,
            mini: true,
            layout_x: 0,
            layout_y: 0,
            layout_height: 32,
            layout_length: 144,
            icon_raw_data: vec![],
            setup_status: 0,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct DashboardLayout {
    pub pb_file_version: String,
    pub pb_file_hash_code: String,
    pub pos: Option<u8>,
    pub widget_seq: Vec<u8>,
    pub watchface_layout: WatchfaceLayout,
    pub user_ext_cfg: Vec<DashboardWidget>,
}
impl Default for DashboardLayout {
    fn default() -> Self {
        Self {
            pb_file_version: "1.0.0".into(),
            pb_file_hash_code: String::new(),
            pos: None,
            widget_seq: vec![0, 2, 3, 4, 6],
            watchface_layout: WatchfaceLayout::default(),
            user_ext_cfg: vec![DashboardWidget::default()],
        }
    }
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DashboardFile {
    pub bytes: Vec<u8>,
    pub hash: String,
    pub rejection: Option<String>,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DashboardFileInfo {
    pub version: String,
    pub hash: String,
    pub pos: u32,
    pub widget_count: u32,
    pub widget_seq: Vec<u32>,
    pub user_ext_names: Vec<String>,
    pub watchface_present: bool,
}

fn integers(values: &[u32]) -> Vec<u8> {
    let mut bytes = vec![];
    for (index, n) in values.iter().enumerate() {
        put_int(&mut bytes, index as u64 + 1, (*n).into())
    }
    bytes
}
impl WatchfaceLayout {
    fn encode(&self) -> Vec<u8> {
        let mut face = vec![];
        for (tag, fields) in [
            (
                1,
                &[self.clock_type, self.left_select, self.right_select][..],
            ),
            (2, &[self.align_index, self.clock_type, self.date_en][..]),
            (
                3,
                &[self.align_index, self.date_en, self.temperature_en][..],
            ),
            (4, &[self.align_index, self.world_clock_cnt][..]),
        ] {
            put_bytes(&mut face, tag, &integers(fields))
        }
        face
    }
}
impl DashboardWidget {
    fn encode(&self) -> Vec<u8> {
        let mut ext = vec![];
        put_bytes(&mut ext, 1, self.name.as_bytes());
        if !self.icon_raw_data.is_empty() {
            put_bytes(&mut ext, 4, &self.icon_raw_data)
        }
        put_int(&mut ext, 5, self.setup_status.into());
        put_int(&mut ext, 6, self.widget_position_index.into());
        let object = integers(&[
            self.widget_position_index,
            self.user_ext_index,
            self.container_type,
            self.layout_x as u32,
            self.layout_y as u32,
            self.layout_height,
            self.layout_length,
        ]);
        put_bytes(&mut ext, if self.mini { 2 } else { 3 }, &object);
        ext
    }
}
impl DashboardLayout {
    fn position(&self) -> u8 {
        self.pos.unwrap_or(u8::from(self.widget_seq.is_empty()))
    }
    fn bytes(&self, hash: &str) -> Vec<u8> {
        let mut data = vec![];
        put_bytes(&mut data, 1, self.pb_file_version.as_bytes());
        put_bytes(&mut data, 2, hash.as_bytes());
        put_int(&mut data, 3, self.position().into());
        put_int(&mut data, 4, self.widget_seq.len() as u64);
        if !self.widget_seq.is_empty() {
            let mut ids = Vec::with_capacity(self.widget_seq.len());
            for id in &self.widget_seq {
                varint(&mut ids, (*id).into())
            }
            put_bytes(&mut data, 6, &ids);
        }
        put_bytes(&mut data, 7, &self.watchface_layout.encode());
        for widget in &self.user_ext_cfg {
            put_bytes(&mut data, 8, &widget.encode())
        }
        data
    }
    pub fn rejection(&self) -> Option<String> {
        if self.widget_seq.len() > 5 {
            return Some("The glasses hold up to 5 widgets".into());
        }
        if self.position() == 1 && !self.widget_seq.is_empty() {
            return Some("A centered watchface leaves no room for widgets. Choose left or right, or remove every widget".into());
        }
        [&self.pb_file_version, &self.pb_file_hash_code]
            .into_iter()
            .chain(self.user_ext_cfg.iter().map(|v| &v.name))
            .find(|s| s.len() > 31)
            .map(|s| format!("“{s}” is longer than 31 bytes"))
    }
    fn encode(&self) -> DashboardFile {
        let hash = if self.pb_file_hash_code.trim().is_empty() {
            sha256_hex(&self.bytes(""))[..31].to_owned()
        } else {
            self.pb_file_hash_code.clone()
        };
        DashboardFile {
            bytes: self.bytes(&hash),
            hash,
            rejection: self.rejection(),
        }
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn default_dashboard_layout() -> DashboardLayout {
    DashboardLayout::default()
}

/// Generates the actual bytes for inspection even when a device would reject
/// them. Session uploads enforce the rejection before the first write.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn encode_dashboard_layout(file: DashboardLayout) -> DashboardFile {
    file.encode()
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn parse_dashboard_layout(bytes: Vec<u8>) -> Result<DashboardFileInfo> {
    let fields = parse_fields(&bytes)?;
    let text =
        |fields: &[Field<'_>], tag| decode_mobile_utf8(get_bytes(fields, tag).unwrap_or_default());
    let mut result = DashboardFileInfo {
        version: text(&fields, 1),
        hash: text(&fields, 2),
        pos: get_varint(&fields, 3).unwrap_or(1) as u32,
        widget_count: get_varint(&fields, 4).unwrap_or_default() as u32,
        widget_seq: vec![],
        user_ext_names: vec![],
        watchface_present: false,
    };
    for field in fields {
        match field {
            Field::Varint(6, id) => result.widget_seq.push(id as u32),
            Field::Bytes(6, packed) => {
                let mut i = 0;
                while i < packed.len() {
                    result.widget_seq.push(read_varint(packed, &mut i)? as u32)
                }
            }
            Field::Bytes(7, _) => result.watchface_present = true,
            Field::Bytes(8, ext) => result.user_ext_names.push(text(&parse_fields(ext)?, 1)),
            _ => {}
        }
    }
    Ok(result)
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn dashboard_fragments(data: Vec<u8>, size: Option<i32>) -> Result<Vec<Vec<u8>>> {
    if data.is_empty() {
        return Ok(vec![]);
    }
    let size = size.unwrap_or(FRAGMENT as i32);
    if size <= 0 {
        return Err(invalid(
            "DashboardExtLayout fragment size must be a positive integer",
        ));
    }
    Ok(data.chunks(size as usize).map(<[u8]>::to_vec).collect())
}
pub fn widget_name(id: u32) -> String {
    match id {
        0 => "News",
        1 => "Stocks",
        2 => "Schedule",
        3 => "Health",
        4 => "Quicklist",
        6 => "Note",
        7 => "User widget",
        _ => return format!("Widget {id}"),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use even_protocol::{g2::services as wire, util::bytes_to_hex};
    use serde_json::{Value, json};

    fn layout(v: Value) -> DashboardLayout {
        serde_json::from_value(v).unwrap()
    }
    #[test]
    fn layout_file_roundtrip_and_hash() {
        let file = layout(
            json!({"pbFileVersion":"2.5.0.14","pos":2,"widgetSeq":[0,2,3,7],"userExtCfg":[{"name":"Weather card","widgetPositionIndex":3,"userExtIndex":0,"mini":false,"layoutX":8,"layoutY":16,"layoutHeight":64,"layoutLength":144}]}),
        );
        let packet = file.encode();
        assert_eq!(packet.bytes, file.encode().bytes);
        let fields = parse_fields(&packet.bytes).unwrap();
        assert_eq!(get_bytes(&fields, 6), Some([0, 2, 3, 7].as_slice()));
        assert!(get_bytes(&fields, 5).is_none());
        let parsed = parse_dashboard_layout(packet.bytes).unwrap();
        assert_eq!(parsed.version, "2.5.0.14");
        assert_eq!(parsed.hash, sha256_hex(&file.bytes(""))[..31]);
        assert_eq!((parsed.pos, parsed.widget_count), (2, 4));
        assert_eq!(parsed.widget_seq, [0, 2, 3, 7]);
        assert_eq!(parsed.user_ext_names, ["Weather card"]);
        assert!(parsed.watchface_present);
    }
    #[test]
    fn constraints_and_byte_counts() {
        for v in [
            json!({}),
            json!({"pos":0,"widgetSeq":[0,2,3,4,6]}),
            json!({"pos":1,"widgetSeq":[],"userExtCfg":[]}),
            json!({"userExtCfg":[{"name":"n".repeat(31)}]}),
        ] {
            assert!(layout(v).rejection().is_none())
        }
        for (v, reason) in [
            (
                json!({"pos":0,"widgetSeq":[0,2,3,4,6,7]}),
                "up to 5 widgets",
            ),
            (json!({"pos":1,"widgetSeq":[0]}), "centered watchface"),
            (
                json!({"userExtCfg":[{"name":"n".repeat(32)}]}),
                "longer than 31 bytes",
            ),
            (
                json!({"userExtCfg":[{"name":"한".repeat(11)}]}),
                "longer than 31 bytes",
            ),
        ] {
            assert!(layout(v).rejection().unwrap().contains(reason))
        }
    }
    #[test]
    fn fragments_and_invalid_sizes() {
        let bytes = (0..8288).map(|n| n as u8).collect::<Vec<_>>();
        let parts = dashboard_fragments(bytes.clone(), None).unwrap();
        assert_eq!(
            parts.iter().map(Vec::len).collect::<Vec<_>>(),
            [4094, 4094, 100]
        );
        assert_eq!(parts.concat(), bytes);
        assert!(dashboard_fragments(vec![], None).unwrap().is_empty());
        for size in [0, -4] {
            assert!(dashboard_fragments(vec![1], Some(size)).is_err())
        }
    }
    #[test]
    fn defaults_names_and_repeated_fields() {
        let parsed = parse_dashboard_layout(vec![]).unwrap();
        assert!(parsed.version.is_empty() && parsed.hash.is_empty());
        assert_eq!((parsed.pos, parsed.widget_count), (1, 0));
        assert!(
            parsed.widget_seq.is_empty()
                && parsed.user_ext_names.is_empty()
                && !parsed.watchface_present
        );
        for (n, label) in [
            (0, "News"),
            (1, "Stocks"),
            (2, "Schedule"),
            (3, "Health"),
            (4, "Quicklist"),
            (6, "Note"),
            (7, "User widget"),
            (99, "Widget 99"),
        ] {
            assert_eq!(widget_name(n), label)
        }
        assert_eq!(
            parse_dashboard_layout(vec![48, 3, 50, 2, 0x82, 1, 48, 0])
                .unwrap()
                .widget_seq,
            [3, 130, 0]
        );
        assert!(parse_dashboard_layout(vec![50, 1, 128]).is_err());
    }
    #[test]
    fn custom_expanded_and_mini_layout_matches_pinned_source() {
        let mut file = layout(json!({
        "pbFileVersion":"2.6.0-custom","pos":0,"widgetSeq":[0,3,6,7],
        "watchfaceLayout":{"clockType":2,"leftSelect":5,"rightSelect":8,"alignIndex":1,"dateEn":0,"temperatureEn":0,"worldClockCnt":3},
        "userExtCfg":[{"name":"Custom Weather","widgetPositionIndex":2,"userExtIndex":5,"containerType":4,"mini":false,"layoutX":12,"layoutY":24,"layoutHeight":48,"layoutLength":132,"iconRawData":[1,2,3,4],"setupStatus":7},
        {"name":"Mini","widgetPositionIndex":1,"userExtIndex":1,"containerType":2,"setupStatus":1}]}));
        let full = sha256_hex(&file.bytes(""));
        assert!(file.rejection().is_none());
        assert_eq!(file.encode().hash, full[..31]);
        file.pb_file_hash_code = full;
        let data = file.encode();
        assert!(data.rejection.unwrap().contains("longer than 31 bytes"));
        assert_eq!(
            bytes_to_hex(&data.bytes).to_lowercase(),
            concat!(
                "0a0c322e362e302d637573746f6d124066633735303830343835366537346263626132323035356365653435",
                "6265656666333263653966666463343464646465663061313039376566366133303935351800200432040003",
                "06073a1e0a0608021005180812060801100218001a06080110001800220408011003422b0a0e437573746f6d",
                "2057656174686572220401020304280730021a0f080210051804200c28183030388401421b0a044d696e6928",
                "013001120f080110011802200028003020389001"
            )
        );
    }
    #[test]
    fn requests_responses_and_widget_forms() {
        for (cmd, magic, packet, name, expected) in [
            (
                0,
                10,
                wire::dashboard_ext_request_info(10, 1),
                "ReqPbInfoMsg",
                json!({"cmd":1}),
            ),
            (
                2,
                11,
                wire::dashboard_ext_request_upgrade(11, 0),
                "ReqPbUpgrade",
                json!({"cmd":0}),
            ),
            (
                5,
                12,
                wire::dashboard_ext_send_file(12, 7, 1000, 2, &[1, 2, 3, 4, 5], 0, Some(4094)),
                "SendPbFile",
                json!({"sessionId":7,"totalSize":1000,"fragmentIndex":2,"fragmentPacketSize":4094}),
            ),
            (
                6,
                13,
                wire::dashboard_ext_file_response(13, 7, 1000, 2, 4094, 0, 0),
                "ResPbFile",
                json!({"fragmentIndex":2,"status":0}),
            ),
            (
                1,
                14,
                wire::dashboard_ext_response_info(14, true, "1.0.0", "abc123"),
                "ResPbInfoMsg",
                json!({"isPbFileExist":1,"pbFileVersion":"1.0.0","pbFileHashCode":"abc123"}),
            ),
            (
                3,
                15,
                wire::dashboard_ext_response_upgrade(15, 0),
                "ResPbupgrade",
                json!({"status":0}),
            ),
            (
                4,
                16,
                wire::dashboard_ext_transmit_start(16, 0),
                "NotifyPbTransStart",
                json!({"cmd":0}),
            ),
            (
                7,
                17,
                wire::dashboard_ext_notify_update(17, 0),
                "NotifyPbUpdate",
                json!({"cmd":0}),
            ),
            (
                9,
                18,
                wire::dashboard_ext_widget_ctx_response(18, 1, 0, 2, 0, 55, 3),
                "ResWidgetCtx",
                json!({"status":0,"widgetPositionIndex":2,"mapSessionId":55,"mapFragmentIndex":3}),
            ),
        ] {
            let data = crate::decode_g2_message("DashboardExtPackage".into(), packet).unwrap();
            let parsed: Value = serde_json::from_str(&data).unwrap();
            assert_eq!(parsed["cmdId"], cmd, "{data}");
            assert_eq!(parsed["magicRandom"], magic);
            for (field, expected) in expected.as_object().unwrap() {
                assert_eq!(&parsed[name][field], expected, "{data}")
            }
        }
        let file=layout(json!({"userExtCfg":[{"name":"mini","mini":true,"iconRawData":[9,8]},{"name":"exp","mini":false,"layoutX":5}]})).encode();
        let fields = parse_fields(&file.bytes).unwrap();
        let widgets: Vec<_> = fields
            .iter()
            .filter_map(|f| {
                if let Field::Bytes(8, v) = f {
                    Some(parse_fields(v).unwrap())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(widgets.len(), 2);
        for (fields, key) in widgets.iter().zip([2, 3]) {
            assert!(get_bytes(fields, key).is_some() && get_bytes(fields, 5 - key).is_none());
        }
        assert_eq!(get_bytes(&widgets[0], 4), Some([9, 8].as_slice()));
    }
}
