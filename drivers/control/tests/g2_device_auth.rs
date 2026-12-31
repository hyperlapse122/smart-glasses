use even_protocol::g2::frame;
use glasses_control::{G2DeviceAuthReply, decode_g2_device_auth, g2_device_auth_frames};

fn reply(payload: &[u8], mtu: usize) -> Vec<Vec<u8>> {
    frame::encode_frame(payload, 0x80, 0x21, mtu, 7, 2, 1)
}

#[test]
fn raw_request_matches_pinned_dev_cfg_bytes_and_uses_the_requested_sequence() {
    let payload = [8, 4, 16, 0x65, 0x1a, 4, 8, 1, 16, 4];
    for mtu in [23, 247] {
        assert_eq!(
            g2_device_auth_frames(0x65, mtu, 0x65).unwrap(),
            frame::encode_frame(&payload, 0x80, 0x20, mtu.into(), 0x65, 1, 2)
        );
    }
    assert!(g2_device_auth_frames(0, 22, 0).is_err());
    assert!(g2_device_auth_frames(256, 247, 0).is_err());
}

#[test]
fn echo_sec_auth_and_rejection_keep_their_own_results() {
    for (magic, body, sec_auth, result) in [
        (101, vec![], false, 0),
        (7, vec![8, 1], true, 0),
        (9, vec![24, 3], false, 3),
    ] {
        let mut payload = vec![8, 4, 16, magic, 26, body.len() as u8];
        payload.extend(body);
        for mtu in [23, 247] {
            let message = decode_g2_device_auth(reply(&payload, mtu)).unwrap();
            assert_eq!(
                message,
                G2DeviceAuthReply {
                    magic: magic.into(),
                    result,
                    sec_auth
                }
            );
        }
    }
}

#[test]
fn corrupt_truncated_mixed_and_non_auth_notifications_never_indicate_success() {
    let mut fragments = reply(&[8, 4, 16, 7, 26, 2, 8, 1], 23);
    assert!(fragments.len() > 1);
    assert!(decode_g2_device_auth(vec![]).is_err());
    assert!(decode_g2_device_auth(fragments[1..].to_vec()).is_err());
    fragments.reverse();
    assert!(decode_g2_device_auth(fragments).is_err());
    let mut corrupt = reply(&[8, 4, 16, 7, 26, 0], 247);
    *corrupt[0].last_mut().unwrap() ^= 1;
    assert!(decode_g2_device_auth(corrupt).is_err());
    for payload in [
        &[8, 4, 24, 1][..],
        &[8, 4, 26, 1, 8],
        &[8, 5, 26, 0],
        &[8, 4, 16, 2],
    ] {
        assert!(decode_g2_device_auth(reply(payload, 247)).is_err());
    }
}
