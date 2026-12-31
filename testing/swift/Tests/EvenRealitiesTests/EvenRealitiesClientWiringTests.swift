import XCTest
import EvenRealitiesCore
@testable import EvenRealities

private let writeUUID = "00002760-08c2-11e1-9073-0e8ac72e5401"

@MainActor
final class EvenRealitiesClientWiringTests: XCTestCase {
    func testReportCarriesTheEnvironmentAndTheDiscoveredProfile() async throws {
        let client = EvenRealitiesClient(transport: LensTransport())
        XCTAssertEqual(client.sessionReport.environment.bluetooth, .unchecked)
        XCTAssertEqual(client.sessionReport.environment.backend, .hardware)
        client.startScan()
        await client.waitForTransportIdle()
        XCTAssertEqual(client.sessionReport.environment.bluetooth, .ready)
        client.connect(Device(id: "right", name: "Even G2_S21_R_0201", role: .right))
        await client.waitForTransportIdle()
        let link = try XCTUnwrap(client.sessionReport.links.first { $0.role == .g2Right })
        XCTAssertEqual(link.discoveredGatt, [DiscoveredGattService(uuid: "00002760-08c2-11e1-9073-0e8ac72e5450", characteristics: [writeUUID])])
        await client.close()
        XCTAssertTrue(client.sessionReport.closed)
    }

    /// Companion-session 552, the iOS half.
    func testRingWithASystemIdentifierBecomesReadyWithoutBondControlOrGlassesBinding() async throws {
        let transport = LensTransport()
        transport.answersRing = true
        let client = EvenRealitiesClient(transport: transport)
        let id = "6F1A2B3C-4D5E-4F60-9A8B-0C1D2E3F4A5B"
        client.connect(Device(id: id, name: "EVEN R1_000101", role: .ring))
        let deadline = Date().addingTimeInterval(5)
        func ring() -> LinkSnapshot? { client.snapshot.links.first { $0.role == .r1 } }
        while ring()?.phase != .ready && Date() < deadline { await client.waitForTransportIdle(); await Task.yield() }
        XCTAssertEqual(ring()?.phase, .ready)
        XCTAssertEqual(ring()?.bondState, .skipped)
        XCTAssertNil(client.error)
        XCTAssertNil(client.snapshot.error)
        XCTAssertEqual(client.sessionReport.environment.backend, .hardware)
        XCTAssertEqual(client.sessionReport.environment.executesFirmware, false)
        let writes = transport.writes.count
        client.performAction("action.console.ring-bind-to-glasses")
        await client.waitForTransportIdle()
        XCTAssertNotNil(client.error)
        XCTAssertEqual(transport.writes.count, writes)
        XCTAssertFalse(client.snapshot.ringOwnership.linkedToGlasses)
        await client.close()
    }

    /// Firmware-owners 314 and companion-session 609: a slow operation of one role does not hold another role.
    func testAHeldLensReleaseHoldsNeitherTheRingNorItsFirmwareRelease() async throws {
        let transport = LensTransport()
        transport.answersRing = true
        let client = EvenRealitiesClient(transport: transport)
        client.connect(Device(id: "right", name: "Even G2_S21_R_0201", role: .right))
        client.connect(Device(id: "ring", name: "EVEN R1_000101", role: .ring))
        func phase(_ role: EvenRealitiesCore.DeviceRole) -> LinkPhase? { client.snapshot.links.first { $0.role == role }?.phase }
        try await wait { phase(.r1) == .ready && phase(.g2Right) == .authenticating }

        transport.holdsRelease = "right"
        client.disconnect(.right)
        try await wait { transport.held != nil }
        let bytes = Data([1, 2, 3])
        try await client.sendRawConfirmed(role: .ring, characteristic: "bae80012-4f05-4503-8e65-3af1f7329d1f", data: bytes)
        XCTAssertEqual(transport.writes.last, bytes)
        try await client.releaseForFirmware(.ring)
        XCTAssertEqual(transport.released, ["ring"])
        XCTAssertNotNil(transport.held, "The lens release ended early")

        // The next connection of the held role still waits for its own release.
        let connections = transport.connections
        client.connect(Device(id: "right", name: "Even G2_S21_R_0201", role: .right))
        client.connect(Device(id: "ring", name: "EVEN R1_000101", role: .ring))
        try await wait { phase(.r1) == .ready }
        XCTAssertEqual(transport.connections, connections + 1)
        transport.holdsRelease = nil
        transport.held?.resume()
        transport.held = nil
        try await wait { transport.connections == connections + 2 }
        XCTAssertEqual(transport.released, ["ring", "right"])
        await client.close()
    }

    func testFirmwareReleaseReportsOnlyItsOwnFailure() async throws {
        let transport = LensTransport()
        let client = EvenRealitiesClient(transport: transport)
        client.connect(Device(id: "right", name: "Even G2_S21_R_0201", role: .right))
        client.connect(Device(id: "ring", name: "EVEN R1_000101", role: .ring))
        await client.waitForTransportIdle()
        transport.refusesRelease = "right"
        client.disconnect(.right)
        try await client.releaseForFirmware(.ring)
        await client.waitForTransportIdle()

        client.connect(Device(id: "ring", name: "EVEN R1_000101", role: .ring))
        await client.waitForTransportIdle()
        transport.refusesRelease = "ring"
        do { try await client.releaseForFirmware(.ring); XCTFail("The refused release was accepted") } catch TransportError.bridge(let code, _) {
            XCTAssertEqual(code, "RELEASE_FAILED")
        }
        await client.close()
    }

    /// A link that timed out is still open on the phone, and Bluetooth refuses a second one to the same device.
    func testRetryAfterATimeoutReleasesTheOldConnectionFirst() async throws {
        for answersLate in [true, false] {
            let phone = ManualPhone(time: 1_000), transport = LensTransport()
            transport.refusesSecondLink = true
            let client = EvenRealitiesClient(transport: transport, clock: DeviceClock(host: phone))
            func link() -> LinkSnapshot? { client.snapshot.links.first { $0.role == .r1 } }
            client.connect(Device(id: "ring", name: "EVEN R1_000101", role: .ring))
            for _ in 0..<20 where link()?.phase != .failed {
                await client.waitForTransportIdle()
                phone.advance(5_000)
            }
            await client.waitForTransportIdle()
            XCTAssertEqual(link()?.phase, .failed)
            XCTAssertEqual(transport.calls, ["connect ring-1"], "The phone keeps the link that timed out")

            transport.answersRing = true
            // Some transports report the loss that the release caused, others only end the call.
            transport.reportsRelease = !answersLate
            client.retry(.ring)
            await client.waitForTransportIdle()
            XCTAssertEqual(transport.calls, ["connect ring-1", "disconnect ring-1", "connect ring-2"])
            XCTAssertEqual(link()?.phase, .ready, "\(client.error ?? "no error")")
            transport.onEvent?(.disconnected(connectionID: "ring-1", reason: "late"))
            await client.waitForTransportIdle()
            XCTAssertEqual(link()?.phase, .ready)
            XCTAssertEqual(transport.calls.count, 3)
            await client.close()
        }
    }

    private func wait(_ condition: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(5)
        while !condition() {
            guard Date() < deadline else { throw TransportError.operationInProgress }
            await Task.yield()
        }
    }

    func testRawWriteIsConfirmedOnlyAfterTheTransportTookIt() async throws {
        let transport = LensTransport()
        transport.answersRing = true
        let client = EvenRealitiesClient(transport: transport)
        client.connect(Device(id: "ring", name: "EVEN R1_000101", role: .ring))
        let deadline = Date().addingTimeInterval(5)
        while client.snapshot.links.first(where: { $0.role == .r1 })?.phase != .ready && Date() < deadline { await client.waitForTransportIdle(); await Task.yield() }
        transport.answersRing = false
        let characteristic = "bae80012-4f05-4503-8e65-3af1f7329d1f", bytes = Data([1, 2, 3])

        try await client.sendRawConfirmed(role: .ring, characteristic: characteristic, data: bytes)
        XCTAssertEqual(transport.writes.last, bytes)

        transport.refusesWrites = true
        do {
            try await client.sendRawConfirmed(role: .ring, characteristic: characteristic, data: bytes)
            XCTFail("The transport refused the write")
        } catch { guard case TransportError.invalidResponse = error else { return XCTFail("\(error)") } }

        await client.close()
        do {
            try await client.sendRawConfirmed(role: .ring, characteristic: characteristic, data: bytes)
            XCTFail("The client is closed")
        } catch { guard case TransportError.connectionClosed = error else { return XCTFail("\(error)") } }
    }

    /// Companion-session 683: an unusable configuration is neither hardware nor firmware.
    func testUnavailableTransportReportsNoBackendAndRefusesToScan() async {
        let client = EvenRealitiesClient(transport: NoTransport())
        client.startScan()
        await client.waitForTransportIdle()
        XCTAssertNil(client.sessionReport.environment.backend)
        XCTAssertNil(client.sessionReport.environment.executesFirmware)
        XCTAssertFalse(client.snapshot.scanning)
        XCTAssertNotNil(client.error ?? client.snapshot.error)
        await client.close()
    }

    func testBlockedBluetoothIsReported() async {
        let transport = LensTransport()
        transport.bluetoothReady = false
        let client = EvenRealitiesClient(transport: transport)
        client.refreshBluetoothAccess()
        XCTAssertEqual(client.sessionReport.environment.bluetooth, .blocked)
        await client.close()
    }

    func testSecretsStayOutOfTheStateTheReportAndTheLog() async throws {
        let transport = LensTransport()
        let client = EvenRealitiesClient(transport: transport)
        try client.setRedactedSecrets(["private-pairing-code"])
        client.connect(Device(id: "right", name: "Even G2_S21_R_0201", role: .right))
        await client.waitForTransportIdle()
        transport.onEvent?(.disconnected(connectionID: "right-1", reason: "Bridge refused private-pairing-code", retryable: false))
        await client.waitForTransportIdle()
        XCTAssertEqual(client.snapshot.links.first { $0.role == .g2Right }?.phase, .failed)
        for published in [String(describing: client.snapshot), String(describing: client.sessionReport), String(describing: client.diagnostics)] {
            XCTAssertFalse(published.contains("private-pairing-code"), published)
        }
        await client.close()
    }

    func testSessionWaitsForItsNextDeadlineInsteadOfPolling() async throws {
        let phone = ManualPhone(time: 1_000)
        let transport = LensTransport()
        let client = EvenRealitiesClient(transport: transport, clock: DeviceClock(host: phone))
        XCTAssertEqual(phone.waits, [], "An idle session has nothing to wait for")
        client.connect(Device(id: "right", name: "Even G2_S21_R_0201", role: .right))
        await client.waitForTransportIdle()
        XCTAssertFalse(transport.writes.isEmpty)
        // What is due at once runs first.
        phone.advance(0)
        await client.waitForTransportIdle()
        // The first request to the lens has a reply limit.
        let due = try XCTUnwrap(phone.waits.first)
        XCTAssertEqual(phone.waits.count, 1)
        XCTAssertGreaterThan(due, phone.time, "The wait ends at a real deadline")
        let writes = transport.writes.count
        phone.advance(due - phone.time - 1)
        await client.waitForTransportIdle()
        XCTAssertEqual(transport.writes.count, writes)
        phone.advance(1)
        await client.waitForTransportIdle()
        // Work that the expired timer set free gets one more turn, and then the wait is a real one again.
        phone.advance(0)
        await client.waitForTransportIdle()
        XCTAssertTrue(phone.waits.allSatisfy { $0 > phone.time }, "\(phone.waits)")
        await client.close()
        XCTAssertEqual(phone.waits, [])
    }

    /// Session-hardening 732.
    func testConnectionThatTheOtherSideClosedIsNeverReopened() async throws {
        for reason in [TransportError.connectionClosed.localizedDescription, "peer_disconnected"] {
            let phone = ManualPhone(time: 1_000)
            let transport = LensTransport()
            let client = EvenRealitiesClient(transport: transport, clock: DeviceClock(host: phone))
            client.connect(Device(id: "right", name: "Even G2_S21_R_0201", role: .right))
            await client.waitForTransportIdle()
            transport.onEvent?(.disconnected(connectionID: "right-1", reason: reason, retryable: true))
            await client.waitForTransportIdle()
            XCTAssertFalse(client.snapshot.reconnectPending)
            phone.advance(120_000)
            await client.waitForTransportIdle()
            XCTAssertEqual(transport.connections, 1)
            let link = client.snapshot.links.first { $0.role == .g2Right }
            XCTAssertEqual(link?.phase, .failed)
            XCTAssertEqual(link?.error, "connection_closed")
            await client.close()
        }
    }

    func testRefusedFirmwareTargetsKeepTheRingConnected() async throws {
        let transport = EmulatedLensTransport()
        let client = EvenRealitiesClient(transport: transport)
        func refusal(_ peer: String = "") -> String? {
            do { _ = try client.r1FirmwareTarget(peer); return nil } catch TransportError.bridge(let code, _) { return code } catch { return "\(error)" }
        }
        XCTAssertEqual(refusal(), "device_not_found")
        let ring = Device(id: "r1", name: "EVEN R1_000101", role: .ring)
        client.startScan()
        transport.onEvent?(.device(ring))
        transport.onEvent?(.device(Device(id: "left", name: "Even G2_S21_L_0201", role: .left)))
        client.connect(ring)
        await client.waitForTransportIdle()
        XCTAssertEqual(refusal("AA:BB:CC:DD:EE:FF"), "device_not_found")
        XCTAssertEqual(refusal("left"), "wrong_device_role")
        XCTAssertEqual(try client.r1FirmwareTarget(), "r1")
        XCTAssertFalse([.idle, .failed].contains(client.snapshot.links.first { $0.role == .r1 }?.phase))
        await client.close()
        XCTAssertEqual(refusal("r1"), "transport_disposed")
    }

    func testPhysicalRingKeepsItsFirmware() async throws {
        let client = EvenRealitiesClient(transport: LensTransport())
        client.connect(Device(id: "r1", name: "EVEN R1_000101", role: .ring))
        await client.waitForTransportIdle()
        XCTAssertThrowsError(try client.r1FirmwareTarget("r1")) { error in
            guard case TransportError.bridge(let code, _) = error else { return XCTFail("\(error)") }
            XCTAssertEqual(code, "r1_image_unavailable")
        }
        XCTAssertFalse([.idle, .failed].contains(client.snapshot.links.first { $0.role == .r1 }?.phase))
        await client.close()
    }
}

@MainActor
private class LensTransport: GattInventoryTransport, BluetoothAccessTransport {
    var onEvent: ((TransportEvent) -> Void)?
    var bluetoothReady: Bool? = true
    var connections = 0
    var writes: [Data] = []
    /// Acknowledges ring requests in the frame format of the shared codec.
    var answersRing = false
    var refusesWrites = false
    /// The device whose release waits until the test resumes it, or fails.
    var holdsRelease: String?
    var refusesRelease: String?
    var held: CheckedContinuation<Void, Never>?
    var released: [String] = []
    /// Like Bluetooth, which holds one link per device until it is released.
    var refusesSecondLink = false
    var reportsRelease = false
    var calls: [String] = []
    private var open: Set<String> = []

    func characteristicInventory(_ connection: GattConnection) throws -> [String: [String]] {
        ["00002760-08c2-11e1-9073-0e8ac72e5450": [writeUUID]]
    }
    func startScan() async throws {}
    func stopScan() async throws {}
    func connect(_ device: Device) async throws -> GattConnection {
        guard !refusesSecondLink || open.insert(device.id).inserted else { throw TransportError.operationInProgress }
        connections += 1
        calls.append("connect \(device.id)-\(connections)")
        return GattConnection(id: "\(device.id)-\(connections)", role: device.role, mtu: 247)
    }
    func disconnect(_ connection: GattConnection) async throws {
        let device = String(connection.id.prefix { $0 != "-" })
        if refusesRelease == device { throw TransportError.invalidResponse }
        if holdsRelease == device { await withCheckedContinuation { held = $0 } }
        released.append(device)
        open.remove(device)
        calls.append("disconnect \(connection.id)")
        if reportsRelease { onEvent?(.disconnected(connectionID: connection.id, reason: "released")) }
    }
    func subscribe(_ connection: GattConnection, characteristic: String, enabled: Bool) async throws {}
    func read(_ connection: GattConnection, characteristic: String) async throws -> Data { Data() }
    func write(_ connection: GattConnection, characteristic: String, data: Data, withResponse: Bool) async throws {
        if refusesWrites { throw TransportError.invalidResponse }
        writes.append(data)
        guard answersRing, connection.role == .ring, data.count >= 13 else { return }
        let reply = try r1CommandFrame(module: data[6], command: data[11], subcommand: data[12], payload: Data([0]), serial: UInt16(data[8]) | UInt16(data[9]) << 8, status: 3)
        onEvent?(.notification(connectionID: connection.id, characteristic: "bae80013-4f05-4503-8e65-3af1f7329d1f", value: reply, deviceTimeMs: nil))
    }
    func close() async {}
}

private final class NoTransport: LensTransport, UnavailableTransport {
    override func startScan() async throws { throw TransportError.bridge(code: "TRANSPORT_UNAVAILABLE", message: "No connection is available.") }
}

/// Runs firmware, but its bridge predates `wait_clock`.
private final class EmulatedLensTransport: LensTransport, DeviceClockTransport {
    func waitForDeviceTime(untilMs: Int64) async throws -> Int64 {
        throw TransportError.bridge(code: "UNKNOWN_COMMAND", message: "unknown command wait_clock")
    }
}
