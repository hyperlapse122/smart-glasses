use even_sdk::firmware::cache::{
    FirmwareCache, FirmwareOwnerState, FirmwareTarget, OfficialRelease, OwnerError,
};
use even_sdk::{BondState, DeviceRole};

const OWNER: FirmwareOwnerState = FirmwareOwnerState {
    disposed: false,
    g2_busy: false,
    r1_busy: false,
    r1_os_bond: BondState::Bonded,
    renode: true,
};
const LEFT: FirmwareTarget<'_> = FirmwareTarget {
    role: Some(DeviceRole::G2Left),
    device_id: "linked-left",
    address: Some("AB:01"),
};
const RIGHT: FirmwareTarget<'_> = FirmwareTarget {
    role: Some(DeviceRole::G2Right),
    device_id: "scanned-right",
    address: Some("AB:02"),
};

#[test]
fn owner_target_resolution_obeys_address_role_and_link_preference() {
    let linked = [LEFT];
    let scanned = [
        RIGHT,
        FirmwareTarget {
            device_id: "scanned-left",
            address: Some("AB:03"),
            ..LEFT
        },
    ];
    let resolve = |role, address| OWNER.validate_start(role, address, &linked, &scanned);
    assert_eq!(
        resolve(DeviceRole::G2Left, Some(" ab:03 "))
            .unwrap()
            .device_id,
        "scanned-left"
    );
    assert_eq!(
        resolve(DeviceRole::G2Left, None).unwrap().device_id,
        "linked-left"
    );
    assert_eq!(
        resolve(DeviceRole::G2Right, Some(" ")).unwrap().device_id,
        "scanned-right"
    );
    assert_eq!(
        resolve(DeviceRole::G2Right, Some("AB:01")).unwrap_err(),
        OwnerError::WrongDeviceRole
    );
    assert_eq!(
        resolve(DeviceRole::G2Left, Some("AB:04")).unwrap_err(),
        OwnerError::DeviceNotFound
    );
    assert_eq!(
        resolve(DeviceRole::R1, None).unwrap_err(),
        OwnerError::DeviceNotFound
    );
}

#[test]
fn owner_preflight_guards_hardware_bond_busy_and_disposed_sessions() {
    let ring = [FirmwareTarget {
        role: Some(DeviceRole::R1),
        device_id: "r1",
        address: Some("AB:00"),
    }];
    for (owner, role, expected) in [
        (
            FirmwareOwnerState {
                disposed: true,
                ..OWNER
            },
            DeviceRole::G2Left,
            OwnerError::Disposed,
        ),
        (
            FirmwareOwnerState {
                disposed: true,
                ..OWNER
            },
            DeviceRole::R1,
            OwnerError::Disposed,
        ),
        (
            FirmwareOwnerState {
                renode: false,
                ..OWNER
            },
            DeviceRole::R1,
            OwnerError::R1ImageUnavailable,
        ),
        (
            FirmwareOwnerState {
                r1_os_bond: BondState::Failed,
                ..OWNER
            },
            DeviceRole::R1,
            OwnerError::BondFailed,
        ),
        (
            FirmwareOwnerState {
                r1_busy: true,
                ..OWNER
            },
            DeviceRole::R1,
            OwnerError::R1Busy,
        ),
        (
            FirmwareOwnerState {
                g2_busy: true,
                ..OWNER
            },
            DeviceRole::G2Right,
            OwnerError::G2Busy,
        ),
    ] {
        assert_eq!(
            owner
                .validate_start(role, None, &ring, &[RIGHT])
                .unwrap_err(),
            expected
        );
    }
    let ring_occupied = FirmwareOwnerState {
        r1_busy: true,
        ..OWNER
    };
    assert!(
        ring_occupied
            .validate_start(DeviceRole::G2Right, None, &ring, &[RIGHT])
            .is_ok()
    );
    let lenses_occupied = FirmwareOwnerState {
        g2_busy: true,
        ..OWNER
    };
    assert!(
        lenses_occupied
            .validate_start(DeviceRole::R1, None, &ring, &[RIGHT])
            .is_ok()
    );
}

#[test]
#[ignore = "requires an existing local cache with pinned release files"]
fn locally_supplied_releases_pass_transfer_validation_and_reject_mixed_r1_members() {
    let root = std::env::var_os("EVEN_FIRMWARE_CACHE").expect("set EVEN_FIRMWARE_CACHE");
    let cache = FirmwareCache::new(root);
    assert!(cache.prepare_g2_transfer(None).is_ok());
    assert!(cache.prepare_r1_transfer(None).is_ok());

    let current = OfficialRelease::R1.spec();
    let previous = OfficialRelease::PreviousR1.spec();
    let packages = [
        cache.read(&current, None).unwrap(),
        cache.read(&previous, None).unwrap(),
    ];
    for (i, spec) in [current, previous].into_iter().enumerate() {
        let dat = &packages[i]["application.dat"];
        let bin = &packages[i]["application.bin"];
        assert!(
            even_sdk::r1_dfu::R1FirmwareTransfer::new(
                spec.version.into(),
                dat.clone(),
                bin.clone()
            )
            .is_ok()
        );
        assert!(
            even_sdk::r1_dfu::R1FirmwareTransfer::new(
                spec.version.into(),
                packages[1 - i]["application.dat"].clone(),
                bin.clone(),
            )
            .is_err()
        );
    }
}

#[test]
fn ota_readback_requires_ready_lens_identity_pair_and_generation() {
    use even_sdk::firmware::cache::{G2VersionReadback, G2VersionVerification};
    use even_sdk::{DiscoveredDevice, LinkPhase, LinkSnapshot};
    let left = DiscoveredDevice {
        role: DeviceRole::G2Left,
        device_id: "left".into(),
        name: "Even G2_S21_L_1111".into(),
        rssi: -30,
    };
    let right = DiscoveredDevice {
        role: DeviceRole::G2Right,
        device_id: "right".into(),
        name: "even g2_s21_r_1111".into(),
        rssi: -30,
    };
    let link = |peer: &DiscoveredDevice, generation| LinkSnapshot {
        role: peer.role,
        device_id: peer.device_id.clone(),
        generation,
        phase: LinkPhase::Ready,
        authenticated: true,
        time_synced: false,
        mtu: 247,
        error: None,
        bond_state: BondState::Skipped,
        bond_detail: None,
    };
    let target_version = "2.5.1.12";
    let sample = G2VersionReadback {
        right: &right,
        generation: 7,
        left_version: Some(" 2.5.1.12 "),
        right_version: Some("2.4.1.4"),
    };
    let previous_link = [link(&left, 4), link(&right, 6)];
    assert_eq!(sample.verify(&left, target_version, &previous_link), None);
    assert_eq!(sample.verify(&right, target_version, &previous_link), None);
    let fresh = [link(&left, 4), link(&right, 7)];
    assert_eq!(
        sample.verify(&left, target_version, &fresh),
        Some(G2VersionVerification::Confirmed(target_version)),
    );
    assert_eq!(
        sample.verify(&right, target_version, &fresh),
        Some(G2VersionVerification::Mismatch("2.4.1.4")),
    );
    let unavailable = G2VersionReadback {
        right_version: None,
        ..sample
    };
    assert_eq!(
        unavailable.verify(&right, target_version, &fresh),
        Some(G2VersionVerification::Unavailable),
    );
    assert_eq!(
        sample.verify(&left, target_version, &[link(&right, 7)]),
        None
    );

    let unrelated = DiscoveredDevice {
        name: "Even G2_S21_R_9999".into(),
        device_id: "other-right".into(),
        ..right.clone()
    };
    let sample = G2VersionReadback {
        right: &unrelated,
        ..sample
    };
    let links = [link(&left, 4), link(&unrelated, 7)];
    assert_eq!(sample.verify(&left, target_version, &links), None);
    assert_eq!(sample.verify(&right, target_version, &links), None);
}
