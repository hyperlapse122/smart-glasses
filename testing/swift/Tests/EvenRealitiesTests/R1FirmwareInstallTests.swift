import Foundation
import XCTest
import EvenRealitiesCore
@testable import EvenRealities

private let imageVersion = "2.5.1.0007"
private let control = "8ec90001-f315-4f60-9fb8-838830daea50"
private let packet = "8ec90002-f315-4f60-9fb8-838830daea50"
private let buttonless = "8ec90003-f315-4f60-9fb8-838830daea50"
private let setReceipts: UInt8 = 2
private let select: UInt8 = 6

/// The production transfer engine with the pinned, signed image. Set EVEN_TEST_R1_INIT and EVEN_TEST_R1_APPLICATION.
@MainActor
final class R1FirmwareInstallTests: XCTestCase {
    private var initPacket = Data()
    private var image = Data()

    override func setUp() async throws {
        let environment = ProcessInfo.processInfo.environment
        guard let initPath = environment["EVEN_TEST_R1_INIT"], let imagePath = environment["EVEN_TEST_R1_APPLICATION"] else {
            throw XCTSkip("Private pinned R1 fixtures not configured")
        }
        initPacket = try Data(contentsOf: URL(fileURLWithPath: initPath))
        image = try Data(contentsOf: URL(fileURLWithPath: imagePath))
    }

    private func updater(_ ring: DfuRing) -> (R1FirmwareUpdater, Log) {
        let log = Log()
        let updater = R1FirmwareUpdater(transport: ring, releaseSession: { ring.events.append("release") })
        updater.onStatus = { log.add($0) }
        return (updater, log)
    }

    private func install(_ updater: R1FirmwareUpdater, _ application: Data? = nil) async throws {
        try await updater.update(peer: "r1", version: imageVersion, initPacket: initPacket, application: application ?? image, emulated: true)
    }

    private func refusal(_ updater: R1FirmwareUpdater, _ application: Data? = nil) async -> Error? {
        do { try await install(updater, application); return nil } catch { return error }
    }

    func testInstallsTheSignedImageAfterReleasingTheSessionLink() async throws {
        let ring = DfuRing(imageSize: image.count)
        let (updater, log) = updater(ring)
        try await install(updater)
        XCTAssertEqual(ring.events, ["release", "connect", "subscribe:\(buttonless)", "enter", "connect", "subscribe:\(control)", "disconnect"])
        XCTAssertEqual(ring.entered, [Data([1])])
        XCTAssertEqual(ring.committed[1], initPacket)
        XCTAssertEqual(ring.committed[2], image)
        XCTAssertEqual(ring.controls.prefix(7).map { $0[0] }, [setReceipts, select, 1, 3, 4, setReceipts, select])
        XCTAssertEqual(ring.controls.filter { $0[0] == setReceipts }.map { $0[1] }, [0, 12])
        let objects = stride(from: 0, to: image.count, by: 4_096).map { min(4_096, image.count - $0) }
        XCTAssertEqual(ring.created, [1: [initPacket.count], 2: objects])
        XCTAssertEqual(ring.controls.filter { $0[0] == 4 }.count, 1 + objects.count)
        XCTAssertEqual(ring.packetSizes.count, ([initPacket.count] + objects).reduce(0) { $0 + ($1 + 19) / 20 })
        XCTAssertTrue(ring.packetSizes.allSatisfy { $0 <= 20 })
        XCTAssertTrue(log.phases.contains("entry:running"))
        XCTAssertFalse(log.completedEarly, "Only a finished update may report every byte as complete")
        XCTAssertFalse(log.notices.contains("R1_DFU_FAILED"))
        XCTAssertEqual(log.entryLabels, ["R1_DFU_BUTTONLESS"])
        XCTAssertEqual(log.notices.last, "R1_DFU_COMPLETE")
        XCTAssertEqual(log.last?.transfer?.offset, UInt32(image.count))
        XCTAssertNil(log.last?.message)
        XCTAssertNil(log.last?.errorCode)
        XCTAssertTrue(ring.closed)
    }

    func testRingWithoutTheButtonlessServiceIsAlreadyInItsBootloader() async throws {
        let missingService = { (attempt: Int) -> Error? in
            attempt == 1 ? TransportError.bridge(code: "SERVICE_NOT_FOUND", message: "Required service not found: FE59") : nil
        }
        let missing = DfuRing(imageSize: image.count); missing.hasButtonless = false
        let refused = DfuRing(imageSize: image.count); refused.refuse = missingService
        for ring in [missing, refused] {
            let (updater, log) = updater(ring)
            try await install(updater)
            XCTAssertEqual(ring.connections, 2)
            XCTAssertTrue(ring.entered.isEmpty)
            XCTAssertEqual(log.entryLabels, ["R1_DFU_BOOTLOADER_MODE"])
            XCTAssertEqual(ring.committed[2], image)
        }
    }

    func testRingWithoutEitherFirmwareProfileFailsAfterBothAttempts() async {
        let ring = DfuRing(imageSize: image.count)
        ring.refuse = { _ in TransportError.bridge(code: "SERVICE_NOT_FOUND", message: "DFU service missing") }
        let (updater, log) = updater(ring)
        _ = await refusal(updater)
        XCTAssertEqual(ring.connections, 2)
        XCTAssertTrue(log.last?.message?.contains("DFU service missing") == true, log.last?.message ?? "nil")
        XCTAssertEqual(log.last?.errorCode, "r1_dfu_entry_failed")
        XCTAssertTrue(ring.controls.isEmpty)
    }

    func testRingThatKeepsItsLinkIsDisconnectedAndUpdated() async throws {
        let ring = DfuRing(imageSize: image.count); ring.staysConnected = true
        let (updater, log) = updater(ring)
        try await install(updater)
        XCTAssertEqual(log.entryLabels, ["R1_DFU_BUTTONLESS", "R1_DFU_BUTTONLESS_NO_DISCONNECT"])
        XCTAssertEqual(Array(ring.events.drop { $0 != "enter" }.prefix(3)), ["enter", "disconnect", "connect"])
        XCTAssertEqual(ring.committed[2], image)
    }

    func testMissingSelectReplyFailsAtTheResponseLimit() async throws {
        let ring = DfuRing(imageSize: image.count); ring.silentSelect = true
        let phone = ManualPhone(time: 1_000)
        let log = Log()
        let updater = R1FirmwareUpdater(transport: ring, releaseSession: {}, clock: DeviceClock(host: phone))
        updater.onStatus = { log.add($0) }
        var finished = false
        let update = Task { defer { finished = true }; return await refusal(updater) }
        let deadline = Date().addingTimeInterval(10)
        while !finished && Date() < deadline {
            await Task.yield()
            // Time passes only once the ring has stopped answering.
            let next = ring.controls.count < 2 ? phone.time : phone.waits.first ?? phone.time
            phone.advance(max(0, next - phone.time))
        }
        let error = await update.value
        XCTAssertNotNil(error)
        XCTAssertEqual(log.last?.errorCode, "r1_dfu_timeout")
        XCTAssertTrue(log.last?.message?.contains("response timed out") == true, log.last?.message ?? "nil")
        XCTAssertEqual(log.notices.last, "R1_DFU_FAILED")
        XCTAssertEqual(ring.controls.map { $0[0] }, [setReceipts, select])
        XCTAssertTrue(ring.packetSizes.isEmpty)
        XCTAssertEqual(ring.events.last, "disconnect")
    }

    func testRefusedPairingTellsThePersonWhatToDo() async {
        let ring = DfuRing(imageSize: image.count)
        ring.refuse = { _ in TransportError.bridge(code: "ble_auth_required", message: "Subscribe failed.") }
        let (updater, log) = updater(ring)
        _ = await refusal(updater)
        XCTAssertEqual(log.last?.errorCode, "ble_auth_required")
        XCTAssertTrue(log.last?.message?.contains("Pair R1 in Bluetooth settings") == true, log.last?.message ?? "nil")
        XCTAssertEqual(ring.connections, 1)
        XCTAssertTrue(ring.controls.isEmpty)
    }

    func testConnectionThatCannotCarryAnUpdateIsClosedWithoutWriting() async {
        let ring = DfuRing(imageSize: image.count); ring.dfuSupported = false
        let (updater, log) = updater(ring)
        _ = await refusal(updater)
        XCTAssertEqual(log.last?.errorCode, "r1_dfu_unsupported")
        XCTAssertEqual(ring.events, ["release", "connect", "disconnect"])
        XCTAssertTrue(ring.entered.isEmpty)
        XCTAssertTrue(ring.controls.isEmpty)
    }

    func testConnectionToALensIsClosedWithoutWriting() async {
        let ring = DfuRing(imageSize: image.count); ring.role = .right
        let (updater, log) = updater(ring)
        _ = await refusal(updater)
        XCTAssertEqual(log.last?.errorCode, "wrong_device_role")
        XCTAssertEqual(ring.events, ["release", "connect", "disconnect"])
        XCTAssertTrue(ring.controls.isEmpty)
    }

    func testStopWhileTheSessionLinkIsReleasedNeverConnects() async throws {
        for stop in ["cancel", "task"] {
            let ring = DfuRing(imageSize: image.count), log = Log(), gate = Gate()
            let updater = R1FirmwareUpdater(transport: ring, releaseSession: { await gate.wait() })
            updater.onStatus = { log.add($0) }
            let update = Task { await refusal(updater) }
            await gate.reached()
            if stop == "cancel" { await updater.cancel() } else { update.cancel() }
            gate.open()
            let error = await update.value
            XCTAssertTrue(error is CancellationError, "\(stop): \(String(describing: error))")
            XCTAssertEqual(ring.connections, 0, stop)
            XCTAssertNil(log.last?.errorCode, stop)
            XCTAssertNil(log.last?.message, stop)
        }
    }

    func testSecondStartDuringTheReleaseIsRefusedAndTheFirstCompletes() async throws {
        let ring = DfuRing(imageSize: image.count), gate = Gate()
        var releases = 0
        let updater = R1FirmwareUpdater(transport: ring, releaseSession: { releases += 1; await gate.wait() })
        let first = Task { await refusal(updater) }
        await gate.reached()
        let second = await refusal(updater)
        guard case TransportError.operationInProgress? = second as? TransportError else { return XCTFail("\(String(describing: second))") }
        XCTAssertEqual(ring.connections, 0)
        gate.open()
        let error = await first.value
        XCTAssertNil(error)
        XCTAssertEqual(releases, 1)
        XCTAssertEqual(ring.committed[2], image)
    }

    func testDamagedImageAndRefusedReleaseNeverReachTheFirmwareLink() async {
        let ring = DfuRing(imageSize: image.count)
        let (updater, log) = updater(ring)
        var damaged = image
        damaged[damaged.count - 1] ^= 0xff
        _ = await refusal(updater, damaged)
        XCTAssertEqual(log.last?.errorCode, "r1_pin_mismatch")
        XCTAssertEqual(ring.events, [])

        let stuck = DfuRing(imageSize: image.count), stuckLog = Log()
        let refused = R1FirmwareUpdater(transport: stuck, releaseSession: { throw TransportError.bridge(code: "RELEASE_FAILED", message: "The link is stuck") })
        refused.onStatus = { stuckLog.add($0) }
        _ = await refusal(refused)
        XCTAssertEqual(stuckLog.last?.errorCode, "session_release_failed")
        XCTAssertEqual(stuckLog.last?.message, "Could not release the session r1 link: The link is stuck")
        XCTAssertEqual(stuck.events, [])
    }

    func testLinkLossDuringATransferIsReportedOnce() async {
        let ring = DfuRing(imageSize: image.count); ring.dropAtHalf = true
        let (updater, log) = updater(ring)
        _ = await refusal(updater)
        XCTAssertEqual(log.last?.errorCode, "disconnected")
        XCTAssertEqual(ring.connections, 2)
    }

    func testSessionDisconnectLeavesARunningUpdateAlone() async throws {
        let link = SessionLink(imageSize: 0), ring = DfuRing(imageSize: image.count), gate = Gate()
        let client = EvenRealitiesClient(transport: link)
        let device = Device(id: "ring", name: "EVEN R1_000101", role: .ring)
        client.startScan()
        link.onEvent?(.device(device))
        client.connect(device)
        await client.waitForTransportIdle()
        XCTAssertEqual(link.connections, 1)
        ring.hold = gate
        let (updater, log) = updater(ring)
        let update = Task { await refusal(updater) }
        await gate.reached()
        client.disconnect(.ring)
        await client.waitForTransportIdle()
        XCTAssertEqual(link.events.last, "disconnect")
        XCTAssertEqual(log.last?.transfer?.phase, .transfer)
        gate.open()
        let error = await update.value
        XCTAssertNil(error)
        XCTAssertEqual(ring.committed[2], image)
        await client.close()
    }

    func testCancelDuringATransferLeavesTheNextUpdateAlone() async throws {
        let ring = DfuRing(imageSize: image.count)
        let (first, log) = updater(ring)
        let halfway = expectation(description: "half of the image")
        ring.onHalf = { halfway.fulfill() }
        let update = Task { await refusal(first) }
        await fulfillment(of: [halfway], timeout: 30)
        await first.cancel()
        let error = await update.value
        XCTAssertTrue(error is CancellationError, "\(String(describing: error))")
        XCTAssertEqual(log.last?.transfer?.phase, .cancelled)
        XCTAssertNil(log.last?.errorCode)

        let next = DfuRing(imageSize: image.count)
        let (second, _) = updater(next)
        try await install(second)
        XCTAssertEqual(next.committed[2], image)
    }
}

/// Holds the release of the session link until the test opens it.
@MainActor
private final class Gate {
    private var opened = false, waiting = false
    private var held: CheckedContinuation<Void, Never>?
    private var watcher: CheckedContinuation<Void, Never>?
    func wait() async {
        waiting = true
        watcher?.resume(); watcher = nil
        if !opened { await withCheckedContinuation { held = $0 } }
    }
    func reached() async { if !waiting { await withCheckedContinuation { watcher = $0 } } }
    func open() { opened = true; held?.resume(); held = nil }
}

@MainActor
private final class Log {
    private(set) var phases: Set<String> = []
    private(set) var completedEarly = false
    private(set) var last: R1FirmwareUpdater.Status?
    private(set) var entryLabels: [String] = []
    private(set) var notices: [String] = []
    func add(_ status: R1FirmwareUpdater.Status) {
        last = status
        if let entry = status.entry { phases.insert("entry:\(entry.phase)") }
        if let transfer = status.transfer, transfer.phase == .complete, transfer.offset < transfer.total { completedEarly = true }
        entryLabels += status.entryEvents.map(\.label)
        notices += status.notices.map(\.label)
    }
}

/// A ring that speaks the Nordic secure DFU protocol. It checks what it is sent, so an update only completes when
/// the real transfer engine delivered the signed init packet and every byte of the image.
@MainActor
private class DfuRing: GattDiscoveryTransport {
    var onEvent: ((TransportEvent) -> Void)?
    var hasButtonless = true
    var dfuSupported = true
    /// The ring keeps the application link open after ENTER_BOOTLOADER.
    var staysConnected = false
    /// Refuses the n-th firmware connection.
    var refuse: (Int) -> Error? = { _ in nil }
    var silentSelect = false
    var dropAtHalf = false
    var onHalf: (() -> Void)?
    /// Holds the transfer at half of the image.
    var hold: Gate?

    var events: [String] = []
    var role = DeviceRole.ring
    private(set) var created: [UInt8: [Int]] = [:]
    private(set) var controls: [Data] = []
    private(set) var packetSizes: [Int] = []
    private(set) var entered: [Data] = []
    private(set) var committed: [UInt8: Data] = [1: Data(), 2: Data()]
    private(set) var connections = 0
    private(set) var closed = false
    private let imageSize: Int
    private var bootloader = false
    private var linkID: String?
    private var receipts = 0
    private var sinceReceipt = 0
    private var checksums: [UInt8: UInt32] = [1: 0, 2: 0]
    private var current: (type: UInt8, size: Int, data: Data)?

    init(imageSize: Int) { self.imageSize = imageSize }

    func startScan() async throws {}
    func stopScan() async throws {}
    func connect(_ device: Device) async throws -> GattConnection {
        events.append("connect")
        connections += 1
        if let error = refuse(connections) { throw error }
        receipts = 0; sinceReceipt = 0; current = nil
        let id = "ring-\(connections)"
        linkID = id
        return GattConnection(id: id, role: role, mtu: 23)
    }
    func disconnect(_ connection: GattConnection) async throws {
        guard linkID == connection.id else { return }
        events.append("disconnect")
        linkID = nil
    }
    func supportsR1Dfu(_ connection: GattConnection) -> Bool { dfuSupported }
    func hasCharacteristic(_ connection: GattConnection, characteristic: String) throws -> Bool {
        characteristic != buttonless || hasButtonless && !bootloader
    }
    func subscribe(_ connection: GattConnection, characteristic: String, enabled: Bool) async throws { events.append("subscribe:\(characteristic)") }
    func read(_ connection: GattConnection, characteristic: String) async throws -> Data { Data() }
    func close() async { closed = true }

    func write(_ connection: GattConnection, characteristic: String, data: Data, withResponse: Bool) async throws {
        guard linkID == connection.id, !closed else { throw TransportError.connectionClosed }
        XCTAssertEqual(withResponse, characteristic != packet, "Only packets go without a response")
        switch characteristic {
        case buttonless:
            events.append("enter"); entered.append(data); bootloader = true
            if !staysConnected { drop() }
        case packet:
            packetSizes.append(data.count)
            guard var object = current else { return XCTFail("A packet arrived before CREATE") }
            object.data.append(data)
            current = object
            checksums[object.type] = Self.crc32(checksums[object.type]!, data)
            if object.type == 2, committed[2]!.count + object.data.count >= imageSize / 2 {
                if dropAtHalf { drop(); return }
                onHalf?(); onHalf = nil
                if let gate = hold { hold = nil; await gate.wait() }
            }
            sinceReceipt += 1
            if receipts > 0, sinceReceipt == receipts { sinceReceipt = 0; reply(Data([0x60, 3, 1]) + checksum(object.type)) }
        default:
            controls.append(data)
            let ok = Data([0x60, data[0], 1])
            switch data[0] {
            case 1:
                let size = data[2..<6].reversed().reduce(0) { $0 << 8 | Int($1) }
                created[data[1], default: []].append(size)
                current = (data[1], size, Data()); sinceReceipt = 0
                reply(ok)
            case setReceipts: receipts = Int(data[1]) | Int(data[2]) << 8; reply(ok)
            case 3: reply(ok + checksum(current?.type ?? 2))
            case 4:
                if let done = current {
                    XCTAssertEqual(done.data.count, done.size, "An object must be whole when it is executed")
                    committed[done.type]!.append(done.data); current = nil
                }
                reply(ok)
            case select:
                if silentSelect { return }
                reply(ok + Self.little(data[1] == 1 ? 512 : 4_096) + checksum(data[1]))
            default: XCTFail("Unknown DFU request \(data[0])")
            }
        }
    }

    private func drop() {
        guard let id = linkID else { return }
        linkID = nil
        onEvent?(.disconnected(connectionID: id, reason: "peer_disconnected"))
    }
    private func reply(_ data: Data) {
        guard let id = linkID else { return }
        onEvent?(.notification(connectionID: id, characteristic: control, value: data, deviceTimeMs: nil))
    }
    private func checksum(_ type: UInt8) -> Data {
        let pending = current.map { $0.type == type ? $0.data.count : 0 } ?? 0
        return Self.little(UInt32(committed[type]!.count + pending)) + Self.little(checksums[type]!)
    }
    private static func little(_ value: UInt32) -> Data { Data((0..<4).map { UInt8(truncatingIfNeeded: value >> (8 * $0)) }) }
    private static func crc32(_ previous: UInt32, _ data: Data) -> UInt32 {
        ~data.reduce(~previous) { crc, byte in
            (0..<8).reduce(crc ^ UInt32(byte)) { value, _ in value >> 1 ^ (value & 1 == 1 ? 0xEDB8_8320 : 0) }
        }
    }
}

/// The ring's normal connection, which takes session writes and never answers.
@MainActor
private final class SessionLink: DfuRing {
    override func write(_ connection: GattConnection, characteristic: String, data: Data, withResponse: Bool) async throws {}
}
