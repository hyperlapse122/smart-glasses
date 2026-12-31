use even_protocol::{
    g2::frame as g2,
    gatt::{
        PeerId,
        uuid::{
            G2_CONTROL_NOTIFY, G2_CONTROL_WRITE, G2_FILE_NOTIFY, R1_MAIN_NOTIFY, R1_MAIN_WRITE,
        },
    },
    proto::fields::Reader,
    r1::frame as r1,
};
use g2_simulator::peers::{MTU, Peer, PeerError};

#[test]
fn right_peer_rejects_invalid_routes_frames_and_generations_without_advancing_setup() {
    let mut peer = Peer::new(PeerId::G2R);
    let auth = g2::encode_single(
        b"\x08\x04\x10\x17\x1a\x04\x08\x01\x10\x04",
        0x80,
        g2::FLAG_SYNC_BOTH,
        MTU.into(),
        42,
        g2::PHONE_SOURCE,
        g2::PHONE_DEST,
    )
    .unwrap();
    peer.connect(1).unwrap();
    assert_eq!(
        peer.subscribe(1, G2_FILE_NOTIFY),
        Err(PeerError::WrongRoute)
    );
    peer.subscribe(1, G2_CONTROL_NOTIFY).unwrap();
    assert_eq!(
        peer.write(1, G2_CONTROL_WRITE, false, &auth).unwrap_err(),
        PeerError::UnexpectedOperation
    );
    peer.disconnect(1).unwrap();
    peer.connect(3).unwrap();
    assert_eq!(
        peer.subscribe(1, G2_CONTROL_NOTIFY),
        Err(PeerError::StaleGeneration)
    );
    assert_eq!(peer.disconnect(1), Err(PeerError::StaleGeneration));
    peer.subscribe(3, G2_CONTROL_NOTIFY).unwrap();
    peer.subscribe(3, G2_FILE_NOTIFY).unwrap();
    assert_eq!(
        peer.write(3, G2_CONTROL_NOTIFY, false, &auth).unwrap_err(),
        PeerError::WrongRoute
    );

    let mut bad = auth.clone();
    bad.push(0);
    assert_eq!(
        peer.write(3, G2_CONTROL_WRITE, false, &bad).unwrap_err(),
        PeerError::InvalidLength
    );
    bad.pop();
    *bad.last_mut().unwrap() ^= 1;
    assert_eq!(
        peer.write(3, G2_CONTROL_WRITE, false, &bad).unwrap_err(),
        PeerError::InvalidCrc
    );
    bad.copy_from_slice(&auth);
    bad[1] = g2::GLASSES_TO_PHONE;
    assert_eq!(
        peer.write(3, G2_CONTROL_WRITE, false, &bad).unwrap_err(),
        PeerError::WrongDirection
    );

    let replies = peer.write(3, G2_CONTROL_WRITE, false, &auth).unwrap();
    let [mirror, reply] = replies.as_slice() else {
        panic!("expected one authorization reply per lens")
    };
    assert_eq!((mirror.peer, reply.peer), (PeerId::G2L, PeerId::G2R));
    assert_eq!(mirror.bytes, reply.bytes);
    let response = g2::parse_frame(&reply.bytes).unwrap();
    assert_eq!(reply.characteristic, G2_CONTROL_NOTIFY);
    assert_eq!(
        (response.src, response.dest, response.sid),
        (g2::GLASSES_SOURCE, g2::GLASSES_DEST, 0x80)
    );
    assert_eq!(Reader::new(&response.payload).int(2), Some(23));
    assert_eq!(Reader::new(&response.payload).bytes(3), Some([].as_slice()));
    assert_eq!(
        peer.write(3, G2_CONTROL_WRITE, false, &auth).unwrap_err(),
        PeerError::DuplicateRequest
    );
}

#[test]
fn ring_peer_accepts_only_a_valid_firmware_pair_request() {
    let mut peer = Peer::new(PeerId::R1);
    peer.connect(1).unwrap();
    peer.subscribe(1, R1_MAIN_NOTIFY).unwrap();
    let app = r1::encode_v2(1, 0, 8, &[1], 15, 0, "app").unwrap();
    let pair = r1::encode_v2(1, 0, 8, &[1], 15, 0, "firmware").unwrap();
    let mut corrupt = pair.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    for malformed in [app, corrupt] {
        assert_eq!(
            peer.write(1, R1_MAIN_WRITE, false, &malformed).unwrap_err(),
            PeerError::InvalidMessage
        );
    }
    let early_time_sync = r1::encode_v2(1, 0, 5, &[], 15, 2, "firmware").unwrap();
    assert_eq!(
        peer.write(1, R1_MAIN_WRITE, false, &early_time_sync)
            .unwrap_err(),
        PeerError::UnexpectedOperation
    );
    let replies = peer.write(1, R1_MAIN_WRITE, false, &pair).unwrap();
    let [reply, status] = replies.as_slice() else {
        panic!("expected a pairing acknowledgement and a status notification")
    };
    let response = r1::decode_frame_struct(&reply.bytes, Some("firmware"), true, true).unwrap();
    assert_eq!(reply.characteristic, R1_MAIN_NOTIFY);
    assert_eq!(
        (response.module, response.cmd, response.sub, response.serial),
        (1, 0, 8, 15)
    );
    assert!(response.ack() && response.ok());
    assert_eq!(response.payload, [0]);
    let update = r1::decode_frame_struct(&status.bytes, Some("firmware"), true, true).unwrap();
    assert_eq!((update.sub, update.status), (8, 2));
    assert_eq!(update.payload, [0]);
}

#[test]
fn disconnect_before_connect_fences_that_generation() {
    let mut peer = Peer::new(PeerId::G2L);
    peer.disconnect(1).unwrap();
    assert_eq!(peer.connect(1), Err(PeerError::StaleGeneration));
    peer.connect(2).unwrap();
    assert_eq!(peer.disconnect(3), Err(PeerError::UnexpectedOperation));
    peer.subscribe(2, G2_CONTROL_NOTIFY).unwrap();
}
