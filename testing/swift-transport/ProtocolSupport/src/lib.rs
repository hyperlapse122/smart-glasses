// SPDX-License-Identifier: Apache-2.0

use even_protocol::device::{Family, Side, classify};
use even_protocol::g2::ota::ota_block_frame_size;
use even_protocol::gatt::{PeerId, bridge::valid_server_message, resolve_peer_characteristic};

fn classify_role(name: &str) -> u8 {
    match classify(name) {
        (Family::G2, Some(Side::Right)) => 1,
        (Family::G2, Some(Side::Left)) => 2,
        (Family::R1, _) => 3,
        _ => 0,
    }
}

// Callers supply a readable buffer of length len for each input. A null
// pointer is valid for an empty Swift buffer.
unsafe fn input<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 {
        return &[];
    }
    // SAFETY: The caller supplies contiguous storage for len bytes.
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swift_transport_classify(ptr: *const u8, len: usize) -> u8 {
    // SAFETY: The input is valid for this call by the FFI contract.
    let bytes = unsafe { input(ptr, len) };
    std::str::from_utf8(bytes).map_or(0, classify_role)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swift_transport_validate_message(ptr: *const u8, len: usize) -> bool {
    // SAFETY: The input is valid for this call by the FFI contract.
    let bytes = unsafe { input(ptr, len) };
    serde_json::from_slice(bytes).is_ok_and(|message| valid_server_message(&message))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swift_transport_validate_ota_block(
    ptr: *const u8,
    len: usize,
    mtu: u16,
) -> bool {
    // SAFETY: The input is valid for this call by the FFI contract.
    let bytes = unsafe { input(ptr, len) };
    ota_block_frame_size(bytes).is_some_and(|size| size + 3 <= usize::from(mtu))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn swift_transport_resolve_characteristic(
    role: u8,
    ptr: *const u8,
    len: usize,
    uuid_out: *mut u8,
    uuid_capacity: usize,
) -> usize {
    let peer = match role {
        1 => PeerId::G2R,
        2 => PeerId::G2L,
        3 => PeerId::R1,
        _ => return 0,
    };
    // SAFETY: The input is valid for this call by the FFI contract.
    let bytes = unsafe { input(ptr, len) };
    let Ok(value) = std::str::from_utf8(bytes) else {
        return 0;
    };
    let Some(resolved) = resolve_peer_characteristic(peer, value) else {
        return 0;
    };
    let uuid = resolved.characteristic.uuid.as_bytes();
    if uuid.len() > uuid_capacity {
        return 0;
    }
    // SAFETY: The caller supplies separate writable storage of uuid_capacity bytes.
    unsafe { std::ptr::copy_nonoverlapping(uuid.as_ptr(), uuid_out, uuid.len()) };
    uuid.len()
}
