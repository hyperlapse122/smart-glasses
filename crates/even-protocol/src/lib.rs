//! Platform independent frame codecs for the Even G2 and R1 protocols.
pub mod bytes;
pub mod crc;
pub mod device;
pub mod errors;
pub mod gatt;
pub mod mobile;
pub mod proto;
pub mod util;
pub mod g2 {
    pub mod efs;
    pub mod frame;
    pub mod hub;
    pub mod image;
    pub mod mobile_services;
    pub mod ota;
    pub mod services;
}
pub mod r1 {
    pub mod dfu;
    pub mod frame;
    pub mod health;
    pub mod phone;
}
pub mod mini_json;
pub mod numeric;
