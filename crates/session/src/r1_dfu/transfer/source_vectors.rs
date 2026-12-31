//! Source R1 DFU object and PRN vectors on the real shared state machine.
use super::*;

#[test]
fn fragments_310_byte_application_and_checks_every_twelve_packets() {
    let init: Vec<u8> = (0..141).map(|i| i as u8).collect();
    let image: Vec<u8> = (0..310).map(|i| i as u8).collect();
    let mut upload = Upload::new(init.clone(), image.clone());
    let mut accumulated = [Vec::new(), Vec::new()];
    let mut packet_lengths = [Vec::new(), Vec::new()];
    let mut controls = Vec::new();
    let mut receipt_count = 0;
    let mut now = 0u64;
    for _ in 0..1000 {
        if matches!(upload.phase, R1DfuPhase::Complete | R1DfuPhase::Failed) {
            break;
        }
        now += 1000;
        let Some(write) = upload.take_write(now) else {
            continue;
        };
        let which = usize::from(upload.application);
        if write.characteristic == dfu::DFU_PACKET_UUID {
            assert!(!write.with_response);
            packet_lengths[which].push(write.data.len());
            accumulated[which].extend_from_slice(&write.data);
            assert!(upload.completed(write.ticket, None, now));
            if upload
                .object
                .as_ref()
                .is_some_and(|t| t.stage == Stage::Receipt)
            {
                let data = &accumulated[which];
                let mut payload = (data.len() as u32).to_le_bytes().to_vec();
                payload.extend_from_slice(&dfu::dfu_crc32(data, None).to_le_bytes());
                assert!(upload.response(dfu::encode_response(dfu::OP_CALC_CRC, 1, &payload), now));
                receipt_count += 1;
            }
        } else {
            assert_eq!(write.characteristic, dfu::DFU_CONTROL_UUID);
            assert!(write.with_response);
            let op = write.data[0];
            controls.push(write.data.clone());
            assert!(upload.completed(write.ticket, None, now));
            let mut payload = Vec::new();
            match op {
                dfu::OP_SELECT => {
                    payload.extend_from_slice(&4096u32.to_le_bytes());
                    payload.extend_from_slice(&0u32.to_le_bytes());
                    payload.extend_from_slice(&0u32.to_le_bytes());
                }
                dfu::OP_CALC_CRC => {
                    let data = &accumulated[which];
                    payload.extend_from_slice(&(data.len() as u32).to_le_bytes());
                    payload.extend_from_slice(&dfu::dfu_crc32(data, None).to_le_bytes());
                }
                dfu::OP_SET_PRN | dfu::OP_CREATE | dfu::OP_EXECUTE => (),
                _ => panic!("unexpected opcode {op}"),
            }
            assert!(upload.response(dfu::encode_response(op, 1, &payload), now));
        }
    }
    assert_eq!(upload.phase, R1DfuPhase::Complete, "{:?}", upload.error);
    assert_eq!(
        (upload.progress().offset, upload.progress().total),
        (310, 310)
    );
    assert_eq!(
        upload
            .notices
            .iter()
            .filter(|n| n.label == "R1_DFU_COMPLETE")
            .count(),
        1
    );
    assert_eq!(accumulated, [init, image]);
    assert_eq!(
        packet_lengths[1],
        vec![
            20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 20, 10
        ]
    );
    let prn: Vec<_> = controls
        .iter()
        .filter(|v| v[0] == dfu::OP_SET_PRN)
        .map(|v| u16::from_le_bytes([v[1], v[2]]))
        .collect();
    assert_eq!(prn, vec![0, 12]);
    assert!(receipt_count >= 1);
    assert_eq!(
        controls.iter().filter(|v| v[0] == dfu::OP_CALC_CRC).count(),
        2
    );
    assert_eq!(
        controls.iter().filter(|v| v[0] == dfu::OP_EXECUTE).count(),
        2
    );
}

#[test]
fn resume_notices_follow_successful_execute_and_rewind_is_immediate() {
    for (application, offset, bad, expected, fragment) in [
        (false, 141, false, "R1_DFU_INIT_RESUME", "already complete"),
        (true, 256, false, "R1_DFU_RESUME", "boundary offset=256B"),
        (true, 512, false, "R1_DFU_RESUME", "already complete"),
        (
            true,
            310,
            true,
            "R1_DFU_REWIND",
            "rewinding to object start 256B",
        ),
    ] {
        let mut u = Upload::new(vec![8; 141], vec![5; 512]);
        u.application = application;
        let image = if application { &u.firmware } else { &u.init };
        let crc = dfu::dfu_crc32(image, Some(offset));
        u.select(
            dfu::SelectResult {
                max_size: 256,
                offset: offset as u32,
                crc: if bad { crc ^ 1 } else { crc },
            },
            100,
        );
        if bad {
            assert_eq!(u.notices.len(), 1);
        } else {
            assert!(
                u.notices.is_empty(),
                "resume must not be reported before execute succeeds"
            );
            let write = u.take_write(101).unwrap();
            assert_eq!(write.data, dfu::encode_execute());
            assert!(u.completed(write.ticket, None, 102));
            assert!(u.response(dfu::encode_response(dfu::OP_EXECUTE, 1, &[]), 103));
            assert!(
                u.notices
                    .iter()
                    .any(|n| n.label == expected && n.at_ms == 103)
            );
        }
        assert_eq!(u.notices[0].label, expected);
        assert!(u.notices[0].summary.contains(fragment));
    }
}

#[test]
fn init_offset_and_maximum_size_have_distinct_typed_errors() {
    let mut invalid_offset = Upload::new(vec![8; 141], vec![5; 100]);
    invalid_offset.select(
        dfu::SelectResult {
            max_size: 4096,
            offset: 146,
            crc: 0,
        },
        1,
    );
    assert_eq!(
        invalid_offset.progress().error_code,
        Some(R1DfuErrorCode::OffsetInvalid)
    );
    assert_eq!(
        invalid_offset
            .notices
            .iter()
            .filter(|n| n.label == "R1_DFU_FAILED")
            .count(),
        1
    );
    assert!(invalid_offset.take_write(2).is_none());
    let mut invalid_size = Upload::new(vec![8; 141], vec![5; 100]);
    invalid_size.select(
        dfu::SelectResult {
            max_size: 140,
            offset: 0,
            crc: 0,
        },
        1,
    );
    assert_eq!(
        invalid_size.progress().error_code,
        Some(R1DfuErrorCode::InvalidObjectSize)
    );
    assert!(invalid_size.take_write(2).is_none());
}

#[test]
fn corrupted_crc_after_mid_object_resume_fails_without_retry() {
    let mut u = Upload::new(vec![8; 141], vec![5; 100]);
    u.application = true;
    let crc = dfu::dfu_crc32(&u.firmware, Some(40));
    u.select(
        dfu::SelectResult {
            max_size: 4096,
            offset: 40,
            crc,
        },
        1,
    );
    for now in 2..5 {
        let w = u.take_write(now).unwrap();
        assert_eq!(w.data, vec![5; 20]);
        assert!(u.completed(w.ticket, None, now));
    }
    let w = u.take_write(5).unwrap();
    assert_eq!(w.data, dfu::encode_calc_crc());
    assert!(u.completed(w.ticket, None, 5));
    assert!(u.response(dfu::encode_response(dfu::OP_CALC_CRC, 1, &[0; 8]), 6));
    assert_eq!(u.phase, R1DfuPhase::Failed);
    assert_eq!(u.error_code, Some(R1DfuErrorCode::CrcMismatch));
    assert!(u.events.is_empty());
    assert_eq!(
        u.notices
            .iter()
            .map(|n| n.label.as_str())
            .collect::<Vec<_>>(),
        ["R1_DFU_FAILED"]
    );
    assert!(u.take_write(1000).is_none());
}

fn seeded_transfer(
    max_size: u32,
    image_len: usize,
    seed_offset: usize,
    corrupted: bool,
) -> (Upload, Vec<usize>, Vec<Vec<u8>>, Vec<u8>) {
    let init = vec![8; 141];
    let image: Vec<u8> = (0..image_len).map(|i| i as u8).collect();
    let mut data = [init.clone(), image[..seed_offset].to_vec()];
    if corrupted && seed_offset > 0 {
        data[1][seed_offset - 1] ^= 0xff;
    }
    let mut upload = Upload::new(init, image.clone());
    let mut packets = Vec::new();
    let mut controls = Vec::new();
    for tick in 1..1000u64 {
        if matches!(upload.phase, R1DfuPhase::Complete | R1DfuPhase::Failed) {
            break;
        }
        let now = tick * 1000;
        let Some(w) = upload.take_write(now) else {
            continue;
        };
        let which = usize::from(upload.application);
        if w.characteristic == dfu::DFU_PACKET_UUID {
            packets.push(w.data.len());
            data[which].extend_from_slice(&w.data);
            assert!(upload.completed(w.ticket, None, now));
            if upload
                .object
                .as_ref()
                .is_some_and(|o| o.stage == Stage::Receipt)
            {
                let mut b = (data[which].len() as u32).to_le_bytes().to_vec();
                b.extend_from_slice(&dfu::dfu_crc32(&data[which], None).to_le_bytes());
                assert!(upload.response(dfu::encode_response(dfu::OP_CALC_CRC, 1, &b), now));
            }
        } else {
            let op = w.data[0];
            controls.push(w.data.clone());
            if op == dfu::OP_CREATE {
                data[which].truncate(upload.object.as_ref().unwrap().start);
            }
            assert!(upload.completed(w.ticket, None, now));
            let mut b = Vec::new();
            match op {
                dfu::OP_SELECT => {
                    let selected_max = if which == 0 && max_size == 0 {
                        4096
                    } else {
                        max_size
                    };
                    b.extend_from_slice(&selected_max.to_le_bytes());
                    b.extend_from_slice(&(data[which].len() as u32).to_le_bytes());
                    b.extend_from_slice(&dfu::dfu_crc32(&data[which], None).to_le_bytes());
                }
                dfu::OP_CALC_CRC => {
                    b.extend_from_slice(&(data[which].len() as u32).to_le_bytes());
                    b.extend_from_slice(&dfu::dfu_crc32(&data[which], None).to_le_bytes());
                }
                dfu::OP_SET_PRN | dfu::OP_CREATE | dfu::OP_EXECUTE => (),
                _ => panic!("unexpected opcode"),
            }
            assert!(upload.response(dfu::encode_response(op, 1, &b), now));
        }
    }
    (upload, packets, controls, data[1].clone())
}

#[test]
fn zero_data_maximum_uses_4096_then_transfers_remainder() {
    let (upload, _, controls, data) = seeded_transfer(0, 5000, 0, false);
    assert_eq!(upload.phase, R1DfuPhase::Complete, "{:?}", upload.error);
    assert!(upload.error.is_none());
    assert_eq!(data, (0..5000).map(|i| i as u8).collect::<Vec<_>>());
    let sizes: Vec<_> = controls
        .iter()
        .filter(|v| v[0] == dfu::OP_CREATE && v[1] == dfu::OBJECT_TYPE_DATA)
        .map(|v| u32::from_le_bytes(v[2..6].try_into().unwrap()))
        .collect();
    assert_eq!(sizes, [4096, 904]);
}

#[test]
fn source_resume_boundary_rewind_mid_object_and_already_complete() {
    for (length, offset, bad, expected_packets, expected_creates, fragment) in [
        (512, 300, true, 13, 1, "rewinding to object start 256B"),
        (512, 256, false, 13, 1, "boundary offset=256B"),
        (100, 40, false, 3, 0, "R1 DFU resumed at 100B"),
        (256, 256, false, 0, 0, "already complete"),
    ] {
        let (u, packets, controls, data) = seeded_transfer(256, length, offset, bad);
        assert_eq!(u.phase, R1DfuPhase::Complete, "{:?}", u.error);
        assert!(u.error.is_none());
        assert_eq!(u.progress().offset, length as u32);
        assert_eq!(data, (0..length).map(|i| i as u8).collect::<Vec<_>>());
        assert_eq!(packets.len(), expected_packets);
        assert_eq!(
            controls
                .iter()
                .filter(|c| c[0] == dfu::OP_CREATE && c[1] == dfu::OBJECT_TYPE_DATA)
                .count(),
            expected_creates
        );
        assert!(u.notices.iter().any(|n| n.label == "R1_DFU_INIT_RESUME"));
        assert!(
            u.notices.iter().any(|n| n.summary.contains(fragment)),
            "{:?}",
            u.notices
        );
        assert!(controls.iter().any(|c| c[0] == dfu::OP_EXECUTE));
    }
}

#[test]
fn repeated_bad_prn_reports_all_three_failed_attempts_without_commit() {
    let mut u = Upload::new(vec![8; 141], vec![5; 310]);
    u.application = true;
    u.select(
        dfu::SelectResult {
            max_size: 4096,
            offset: 0,
            crc: 0,
        },
        0,
    );
    let mut creates = 0;
    let mut executes = 0;
    for tick in 1..200u64 {
        if u.phase == R1DfuPhase::Failed {
            break;
        }
        let now = tick * 1000;
        let Some(w) = u.take_write(now) else { continue };
        if w.characteristic == dfu::DFU_CONTROL_UUID {
            let op = w.data[0];
            if op == dfu::OP_CREATE {
                creates += 1;
            }
            if op == dfu::OP_EXECUTE {
                executes += 1;
            }
            assert!(u.completed(w.ticket, None, now));
            assert!(u.response(dfu::encode_response(op, 1, &[]), now));
        } else {
            assert!(u.completed(w.ticket, None, now));
            if u.object.as_ref().is_some_and(|x| x.stage == Stage::Receipt) {
                assert!(u.response(dfu::encode_response(dfu::OP_CALC_CRC, 1, &[0; 8]), now));
            }
        }
    }
    assert_eq!(u.phase, R1DfuPhase::Failed);
    assert_eq!(u.error_code, Some(R1DfuErrorCode::CrcMismatch));
    assert_eq!(creates, 3);
    assert_eq!(executes, 0);
    assert_eq!(
        u.events.iter().map(|e| e.attempt).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert!(u.events.iter().all(|e| e.label == "R1_DFU_OBJECT_RETRY"));
    assert!(u.notices.iter().any(|n| n.label == "R1_DFU_FAILED"));
    assert!(u.progress().offset < 310);
}

#[test]
fn source_init_crc_mismatch_fails_without_execute_or_application() {
    let mut u = Upload::new(vec![8; 141], vec![5; 100]);
    u.select(
        dfu::SelectResult {
            max_size: 4096,
            offset: 0,
            crc: 0,
        },
        0,
    );
    let create = u.take_write(1).unwrap();
    assert_eq!(
        create.data,
        dfu::encode_create(dfu::OBJECT_TYPE_COMMAND, 141)
    );
    assert!(u.completed(create.ticket, None, 1));
    assert!(u.response(dfu::encode_response(dfu::OP_CREATE, 1, &[]), 1));
    let mut written = 0;
    loop {
        let w = u.take_write(2).unwrap();
        if w.characteristic == dfu::DFU_CONTROL_UUID {
            assert_eq!(w.data, dfu::encode_calc_crc());
            assert!(u.completed(w.ticket, None, 2));
            assert!(u.response(dfu::encode_response(dfu::OP_CALC_CRC, 1, &[0; 8]), 2));
            break;
        }
        written += w.data.len();
        assert!(u.completed(w.ticket, None, 2));
    }
    assert_eq!(written, 141);
    assert_eq!(u.phase, R1DfuPhase::Failed);
    assert_eq!(u.error_code, Some(R1DfuErrorCode::CrcMismatch));
    assert!(!u.application);
    assert_eq!(
        u.notices
            .iter()
            .filter(|n| n.label == "R1_DFU_FAILED")
            .count(),
        1
    );
    assert!(u.take_write(3).is_none());
}

fn single_data_crc_failure_is_retried(receipt_failure: bool) {
    let image: Vec<u8> = (0..310).map(|i| i as u8).collect();
    let mut u = Upload::new(vec![8; 141], image.clone());
    u.application = true;
    u.select(
        dfu::SelectResult {
            max_size: 4096,
            offset: 0,
            crc: 0,
        },
        0,
    );
    let mut received = Vec::new();
    let mut creates = Vec::new();
    let mut corrupted = false;
    for tick in 1..500u64 {
        if matches!(u.phase, R1DfuPhase::Complete | R1DfuPhase::Failed) {
            break;
        }
        let now = tick * 1000;
        let Some(w) = u.take_write(now) else { continue };
        if w.characteristic == dfu::DFU_PACKET_UUID {
            received.extend_from_slice(&w.data);
            assert!(u.completed(w.ticket, None, now));
            if u.object
                .as_ref()
                .is_some_and(|object| object.stage == Stage::Receipt)
            {
                let crc = dfu::dfu_crc32(&received, None);
                let wrong = receipt_failure && !corrupted;
                if wrong {
                    corrupted = true;
                }
                let mut b = (received.len() as u32).to_le_bytes().to_vec();
                b.extend_from_slice(&(if wrong { crc ^ 1 } else { crc }).to_le_bytes());
                assert!(u.response(dfu::encode_response(dfu::OP_CALC_CRC, 1, &b), now));
            }
        } else {
            let op = w.data[0];
            if op == dfu::OP_CREATE {
                creates.push(u32::from_le_bytes(w.data[2..6].try_into().unwrap()));
                received.clear();
            }
            assert!(u.completed(w.ticket, None, now));
            let mut b = Vec::new();
            if op == dfu::OP_CALC_CRC {
                let crc = dfu::dfu_crc32(&received, None);
                let wrong = !receipt_failure && !corrupted;
                if wrong {
                    corrupted = true;
                }
                b.extend_from_slice(&(received.len() as u32).to_le_bytes());
                b.extend_from_slice(&(if wrong { crc ^ 1 } else { crc }).to_le_bytes());
            }
            assert!(u.response(dfu::encode_response(op, 1, &b), now));
        }
    }
    assert!(corrupted);
    assert_eq!(u.phase, R1DfuPhase::Complete, "{:?}", u.error);
    assert_eq!(creates, [310, 310]);
    assert_eq!(received, image);
    assert_eq!(u.events.len(), 1);
    assert_eq!(u.events[0].label, "R1_DFU_OBJECT_RETRY");
    assert_eq!(u.events[0].attempt, 1);
}

#[test]
fn source_receipt_crc_failure_retries_then_commits() {
    single_data_crc_failure_is_retried(true);
}
#[test]
fn source_calculated_crc_failure_retries_then_commits() {
    single_data_crc_failure_is_retried(false);
}
