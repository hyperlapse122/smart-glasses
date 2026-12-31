//! Bluetooth advertisement classification and G2 lens pairing names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    G2,
    R1,
    Unknown,
}

impl Family {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::G2 => "G2",
            Self::R1 => "R1",
            Self::Unknown => "UNKNOWN",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::G2 => "Even G2",
            Self::R1 => "Even R1",
            Self::Unknown => "Other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "LEFT",
            Self::Right => "RIGHT",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }
}

/// Checks the colon-delimited, six-octet form used in GATT advertisements.
pub fn is_mac_address(address: &str) -> bool {
    let bytes = address.as_bytes();
    bytes.len() == 17
        && bytes.iter().enumerate().all(|(index, byte)| {
            if index % 3 == 2 {
                *byte == b':'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

pub fn side_of(name: &str) -> Option<Side> {
    let upper = name.to_uppercase();
    if upper.contains("_L_")
        || upper.contains("_L-")
        || upper.contains("_LEFT_")
        || upper.ends_with(" L")
        || upper.ends_with("_L")
        || upper.ends_with("-L")
        || upper.contains("LEFT")
    {
        Some(Side::Left)
    } else if upper.contains("_R_")
        || upper.contains("_R-")
        || upper.contains("_RIGHT_")
        || upper.ends_with(" R")
        || upper.ends_with("_R")
        || upper.ends_with("-R")
        || upper.contains("RIGHT")
    {
        Some(Side::Right)
    } else {
        None
    }
}
pub fn classify(name: &str) -> (Family, Option<Side>) {
    let name = name.trim();
    let upper = name.to_uppercase();
    let side = side_of(name);
    let b = upper.as_bytes();
    let model = b.len() >= 4
        && ((b[0] == b'S' && b[1] == b'2' && b[2].is_ascii_digit())
            || (b[0] == b'P' && b[1] == b'1' && (b[2] == b'0' || b[2] == b'1')))
        && (b[3] == b'_' || b[3] == b'-');
    let family = if upper.contains("EVEN R1")
        || upper.contains("EVEN_R1")
        || upper.starts_with("B210_")
        || upper.starts_with("DFUTARG")
    {
        Family::R1
    } else if upper.contains("EVEN G2")
        || upper.contains("EVEN_G2")
        || model
        || (upper.contains("G2") && (side.is_some() || upper.contains("G2_")))
    {
        Family::G2
    } else {
        Family::Unknown
    };
    (family, side)
}
pub fn pair_key(name: &str) -> String {
    let mut s = name
        .trim()
        .replace("_L_", "_?_")
        .replace("_R_", "_?_")
        .replace("_LEFT_", "_?_")
        .replace("_RIGHT_", "_?_");
    if s.ends_with('L') || s.ends_with('R') {
        let prefix = &s[..s.len() - 1];
        let trimmed = prefix.trim_end_matches(char::is_whitespace);
        if trimmed.len() != prefix.len() {
            s = format!("{trimmed} ?");
        }
    }
    s.to_uppercase()
}
pub fn counterpart_name(name: &str, side: Option<Side>) -> Option<String> {
    match side? {
        Side::Left if name.contains("_L_") => return Some(name.replacen("_L_", "_R_", 1)),
        Side::Right if name.contains("_R_") => return Some(name.replacen("_R_", "_L_", 1)),
        _ => {}
    }
    for (from, to) in [
        (" L", " R"),
        (" R", " L"),
        ("_L", "_R"),
        ("_R", "_L"),
        ("-L", "-R"),
        ("-R", "-L"),
    ] {
        if let Some(prefix) = name.strip_suffix(from) {
            return Some(format!("{prefix}{to}"));
        }
    }
    None
}
