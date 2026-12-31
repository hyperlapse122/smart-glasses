mod profile;

use even_protocol::g2::frame::{self, FLAG_NOTIFY, GLASSES_DEST, GLASSES_SOURCE};
use even_testkit::{DeviceRole as Role, Rig};
use profile::Backend;

#[test]
fn three_peer_parity() {
    std::thread::scope(|scope| {
        let other = scope.spawn(profile::mock);
        let observed = profile::mock();
        observed.assert_matches(&other.join().unwrap());
    });
}

#[test]
fn device_status_has_its_own_ids_and_cannot_complete_a_request() {
    let mut rig = Rig::new();
    rig.connect_all().unwrap();
    rig.take_traffic();
    rig.advance(13_000).unwrap();
    let mut traffic = rig.traffic();

    // Independent header and message IDs observed on the pinned boards.
    let status = |sid, sync, payload: &[u8]| {
        frame::encode_single(
            payload,
            sid,
            FLAG_NOTIFY,
            247,
            sync,
            GLASSES_SOURCE,
            GLASSES_DEST,
        )
        .unwrap()
    };
    let auth = status(128, 122, &[8, 4, 16, 121, 26, 2, 8, 1]);
    for lens in [Role::G2Left, Role::G2Right] {
        traffic.record(lens, true, &auth);
    }
    for enabled in [1, 0] {
        let silent = status(9, 104, &[8, 3, 16, 6, 42, 2, 16, enabled]);
        traffic.record(Role::G2Right, true, &silent);
    }
    traffic.check_heartbeats([false; 2]);
}
