import CoreBluetooth
import Foundation
import XCTest
import EvenRealitiesCore
@testable import EvenRealities

private let buttonlessUUID = "8ec90003-f315-4f60-9fb8-838830daea50"
private let controlUUID = "8ec90001-f315-4f60-9fb8-838830daea50"

@MainActor
final class R1FirmwareUpdaterTests: XCTestCase {
    func testButtonlessAndBootloaderSubscriptionsPrecedeWritesOnTheirConnections() async throws {
        let transport = FakeDfuTransport(buttonless: true)
        let transfer = FakeDfuTransfer()
        var released = false
        let updater = R1FirmwareUpdater(transport: transport, releaseSession: { released = true }, makeTransfer: { _, _, _ in transfer })
        var labels: [String] = []
        updater.onStatus = { labels.append(contentsOf: $0.notices.map(\.label)) }
        try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true)
        XCTAssertTrue(released)
        XCTAssertEqual(transport.connectCount, 2)
        XCTAssertEqual(transport.writeCount, 2)
        XCTAssertEqual(transport.subscriptionsAtWrite, [buttonlessUUID, controlUUID])
        XCTAssertEqual(transfer.received, 1)
        XCTAssertTrue(transport.closed)
        XCTAssertEqual(labels.filter { $0 == "R1_DFU_RESUME" }.count, 1)
    }

    func testMissingButtonlessFallsBackToBootloader() async throws {
        let transport = FakeDfuTransport(buttonless: false)
        let updater = R1FirmwareUpdater(transport: transport, releaseSession: {}, makeTransfer: { _, _, _ in FakeDfuTransfer() })
        var events: [R1DfuEntryEvent] = []
        updater.onStatus = { events += $0.entryEvents }
        try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true)
        XCTAssertEqual(transport.connectCount, 2)
        XCTAssertEqual(transport.writeCount, 1)
        XCTAssertEqual(events.map(\.label), ["R1_DFU_BOOTLOADER_MODE"])
        XCTAssertEqual(transport.disconnected, ["connection-1", "connection-2"])
        XCTAssertTrue(transport.closed)
    }

    func testBusyAndCancellationWhileAwaitingReply() async throws {
        let transport = FakeDfuTransport(buttonless: false)
        transport.suppressReply = true
        let transfer = FakeDfuTransfer()
        let updater = R1FirmwareUpdater(transport: transport, releaseSession: {}, makeTransfer: { _, _, _ in transfer })
        var status: R1FirmwareUpdater.Status?
        updater.onStatus = { status = $0 }
        let sent = expectation(description: "DFU write sent")
        transport.onTransferWrite = { sent.fulfill() }
        let task = Task { try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true) }
        await fulfillment(of: [sent], timeout: 2)
        do {
            try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true)
            XCTFail("Concurrent transfer succeeded")
        } catch TransportError.operationInProgress {}
        await updater.cancel()
        do { try await task.value; XCTFail("Cancelled transfer succeeded") } catch is CancellationError {}
        XCTAssertTrue(transport.closed)
        XCTAssertTrue(transfer.cancelled)
        XCTAssertEqual(status?.transfer?.phase, .cancelled)
        XCTAssertNil(status?.message)
        XCTAssertEqual(transport.writeCount, 1)
        XCTAssertEqual(transport.connectCount, 2)
    }

    /// Like the emulator transport, the fake closes when a task is cancelled during its write.
    func testStoppingATransferDisconnectsTheRing() async throws {
        for stop in ["cancel", "task", "both"] {
            let transport = FakeDfuTransport(buttonless: false)
            transport.suppressReply = true
            transport.holdsTransferWrite = true
            let updater = R1FirmwareUpdater(transport: transport, releaseSession: {}, makeTransfer: { _, _, _ in FakeDfuTransfer() })
            let sent = expectation(description: "DFU write sent")
            transport.onTransferWrite = { sent.fulfill() }
            let update = Task { try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true) }
            await fulfillment(of: [sent], timeout: 2)
            if stop != "cancel" { update.cancel() }
            if stop != "task" { await updater.cancel() }
            do { try await update.value; XCTFail("\(stop): the transfer went on") } catch is CancellationError {}
            XCTAssertEqual(transport.disconnected, ["connection-1", "connection-2"], stop)
            XCTAssertTrue(transport.closed, stop)
        }
    }

    func testFirmwareAndPeerValidationLeaveTransportUntouched() async throws {
        let transport = FakeDfuTransport(buttonless: true)
        var released = false
        let updater = R1FirmwareUpdater(transport: transport, releaseSession: { released = true })
        for version in ["2.5.1.0007", "2.5.9.9999"] {
            do {
                try await updater.update(peer: "r1", version: version, initPacket: Data(), application: Data(), emulated: true)
                XCTFail("Invalid firmware accepted for \(version)")
            } catch {
                XCTAssertTrue(error.localizedDescription.contains("pinned R1"), "\(error)")
            }
        }
        do {
            try await updater.update(peer: " ", version: "2.5.1.0007", initPacket: Data(), application: Data(), emulated: true)
            XCTFail("Blank peer accepted")
        } catch TransportError.deviceUnavailable {}
        XCTAssertFalse(released)
        XCTAssertEqual(transport.connectCount, 0)
        XCTAssertFalse(transport.closed)
    }

    func testEntryFailuresDoNotWriteOrAssumeBootloaderMode() async throws {
        for step in ["connect", "discover", "subscribe", "role"] {
            let transport = FakeDfuTransport(buttonless: true)
            let error = TransportError.bridge(code: "TEST_GATT_FAILURE", message: "Bluetooth \(step) failed")
            switch step {
            case "connect": transport.connectError = error
            case "discover": transport.discoveryError = error
            case "subscribe": transport.subscribeError = error
            default: transport.role = .right
            }
            let updater = R1FirmwareUpdater(transport: transport, releaseSession: {}, makeTransfer: { _, _, _ in FakeDfuTransfer() })
            var events: [R1DfuEntryEvent] = []
            updater.onStatus = { events += $0.entryEvents }
            do {
                try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true)
                XCTFail("Succeeded after \(step)")
            } catch TransportError.bridge(let code, let message) {
                XCTAssertEqual(code, "DFU_ENTRY")
                XCTAssertEqual(message, step == "role" ? TransportError.deviceUnavailable.localizedDescription : error.localizedDescription)
            }
            XCTAssertEqual(transport.connectCount, 1, step)
            XCTAssertEqual(transport.writeCount, 0, step)
            XCTAssertFalse(events.contains { $0.label == "R1_DFU_BOOTLOADER_MODE" }, step)
            XCTAssertEqual(transport.disconnected, step == "connect" ? [] : ["connection-1"], step)
            XCTAssertTrue(transport.closed, step)
        }
    }

    func testMissingPacketCharacteristicStopsBeforeBootloaderWrites() async throws {
        let transport = FakeDfuTransport(buttonless: false)
        transport.packetAvailable = false
        let updater = R1FirmwareUpdater(transport: transport, releaseSession: {}, makeTransfer: { _, _, _ in FakeDfuTransfer() })
        do {
            try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true)
            XCTFail("Incomplete bootloader profile accepted")
        } catch TransportError.bridge(let code, let message) {
            XCTAssertEqual(code, "DFU_ENTRY")
            XCTAssertTrue(message.contains("8ec90002"))
        }
        XCTAssertEqual(transport.disconnected, ["connection-1", "connection-2"])
        XCTAssertEqual(transport.writeCount, 0)
    }

    func testPairingFailuresGiveRecoveryGuidanceWithoutReconnecting() async throws {
        let securityError = NSError(domain: CBATTError.errorDomain, code: CBATTError.insufficientAuthentication.rawValue)
        for duringConnect in [true, false] {
            let transport = FakeDfuTransport(buttonless: true)
            if duringConnect {
                transport.connectError = TransportError.bridge(code: "r1_bond_required", message: "Bond required")
            } else {
                transport.writeError = securityError
            }
            let updater = R1FirmwareUpdater(transport: transport, releaseSession: {}, makeTransfer: { _, _, _ in FakeDfuTransfer() })
            var message: String?
            updater.onStatus = { message = $0.message }
            do {
                try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true)
                XCTFail("Security failure did not stop the update")
            } catch TransportError.bridge(let code, let detail) {
                XCTAssertEqual(code, duringConnect ? "r1_bond_required" : "ble_auth_required")
                XCTAssertTrue(detail.contains("Pair R1 in Bluetooth settings"))
                XCTAssertEqual(message, detail)
            }
            XCTAssertEqual(transport.connectCount, 1)
            XCTAssertEqual(transport.writeCount, duringConnect ? 0 : 1)
            XCTAssertEqual(transport.disconnected, duringConnect ? [] : ["connection-1"])
            XCTAssertTrue(transport.closed)
        }
    }

    func testButtonlessDisconnectTimeoutReleasesProbeAndContinues() async throws {
        let transport = FakeDfuTransport(buttonless: true)
        transport.disconnectAfterButtonlessWrite = false
        let updater = R1FirmwareUpdater(transport: transport, releaseSession: {}, makeTransfer: { _, _, _ in FakeDfuTransfer() })
        var events: [R1DfuEntryEvent] = []
        updater.onStatus = { events += $0.entryEvents }
        try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true)
        XCTAssertEqual(events.map(\.label), ["R1_DFU_BUTTONLESS", "R1_DFU_BUTTONLESS_NO_DISCONNECT"])
        XCTAssertEqual(transport.disconnected, ["connection-1", "connection-2"])
        XCTAssertEqual(transport.writeCount, 2)
    }

    func testResponseDeadlineFailureDisconnectsAndStopsWrites() async throws {
        let transport = FakeDfuTransport(buttonless: false)
        transport.suppressReply = true
        let transfer = FakeDfuTransfer()
        transfer.responseTimeoutMs = 30
        let updater = R1FirmwareUpdater(transport: transport, releaseSession: {}, makeTransfer: { _, _, _ in transfer })
        do {
            try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true)
            XCTFail("Transfer completed without a response")
        } catch TransportError.bridge(let code, let message) {
            XCTAssertEqual(code, "DFU_TRANSFER")
            XCTAssertTrue(message.contains("response timeout"))
        }
        XCTAssertEqual(transport.disconnected, ["connection-1", "connection-2"])
        XCTAssertEqual(transport.writeCount, 1)
        XCTAssertTrue(transport.closed)
    }

    func testCompletedTransferRemainsSuccessfulIfPeerDisconnectsAfterFinalReply() async throws {
        let transport = FakeDfuTransport(buttonless: false)
        transport.disconnectAfterReply = true
        let updater = R1FirmwareUpdater(transport: transport, releaseSession: {}, makeTransfer: { _, _, _ in FakeDfuTransfer() })
        try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true)
        XCTAssertTrue(transport.closed)
    }

    func testEachUpdateReportsHowItEnded() async throws {
        func results(release: @escaping () async throws -> Void = {}, connectError: Error? = nil) async -> [R1FirmwareResult] {
            let transport = FakeDfuTransport(buttonless: false)
            transport.connectError = connectError
            let updater = R1FirmwareUpdater(transport: transport, releaseSession: release, makeTransfer: { _, _, _ in FakeDfuTransfer() })
            var results: [R1FirmwareResult] = []
            updater.onResult = { results.append($0) }
            try? await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true)
            return results
        }
        let complete = await results()
        XCTAssertEqual(complete, [.complete(version: "test")])
        let refused = await results(release: { throw TransportError.bridge(code: "RELEASE_FAILED", message: "The link is stuck") })
        XCTAssertEqual(refused, [.rejected(code: "session_release_failed", message: "Could not release the session r1 link: The link is stuck")])
        let failed = await results(connectError: TransportError.bridge(code: "TEST_GATT_FAILURE", message: "Bluetooth connect failed"))
        XCTAssertEqual(failed, [.failed(code: "r1_dfu_entry_failed", message: "Bluetooth connect failed")])
    }

    func testCancelDuringTheReleaseNeverConnectsAndASecondStartIsRefused() async throws {
        let transport = FakeDfuTransport(buttonless: false)
        let releasing = expectation(description: "release started")
        var finishRelease: CheckedContinuation<Void, Never>?
        let updater = R1FirmwareUpdater(transport: transport, releaseSession: {
            await withCheckedContinuation { finishRelease = $0; releasing.fulfill() }
        }, makeTransfer: { _, _, _ in FakeDfuTransfer() })
        var results: [R1FirmwareResult] = []
        updater.onResult = { results.append($0) }
        let update = Task { try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true) }
        await fulfillment(of: [releasing], timeout: 2)
        do {
            try await updater.update(peer: "r1", version: "test", initPacket: Data(), application: Data(), emulated: true)
            XCTFail("A second update started")
        } catch TransportError.operationInProgress {}
        await updater.cancel()
        finishRelease?.resume()
        do { try await update.value; XCTFail("Cancelled update succeeded") } catch is CancellationError {}
        XCTAssertEqual(results, [.rejected(code: "r1_dfu_busy", message: "An R1 DFU transfer is already running"), .cancelled])
        XCTAssertEqual(transport.connectCount, 0)
    }

    func testFirmwareResultsReachTheSession() async throws {
        let client = EvenRealitiesClient(transport: FakeDfuTransport(buttonless: false))
        client.connect(Device(id: "r1", name: "EVEN R1_000101", role: .ring))
        await client.waitForTransportIdle()
        try await client.releaseForFirmware(.ring)
        client.reportR1FirmwareResult(.failed(code: "r1_dfu_timeout", message: "No reply"))
        XCTAssertEqual(client.snapshot.error, "r1_dfu_timeout: No reply")
        XCTAssertEqual(client.snapshot.links.first { $0.role == .r1 }?.error, "r1_dfu_timeout: No reply")
        client.reportR1FirmwareResult(.complete(version: "test"))
        let labels = client.diagnostics.map(\.label)
        for label in ["R1_DFU_RELEASE_SESSION", "DISCONNECTED", "R1_DFU_FAILED", "R1_DFU_COMPLETE"] {
            XCTAssertTrue(labels.contains(label), "\(label) in \(labels)")
        }
        await client.close()
    }
}

@MainActor
private final class FakeDfuTransport: GattDiscoveryTransport {
    var onEvent: ((TransportEvent) -> Void)?
    let buttonless: Bool
    var connectCount = 0
    var writeCount = 0
    var closed = false
    var connectError: Error?
    var discoveryError: Error?
    var subscribeError: Error?
    var writeError: Error?
    var role = DeviceRole.ring
    var packetAvailable = true
    var disconnectAfterButtonlessWrite = true
    var disconnected: [String] = []
    var subscriptionsAtWrite: [String] = []
    private var subscriptions: [String: String] = [:]
    var disconnectAfterReply = false
    var suppressReply = false
    var holdsTransferWrite = false
    private var held: CheckedContinuation<Void, Error>?
    var onTransferWrite: (() -> Void)?
    init(buttonless: Bool) { self.buttonless = buttonless }
    func startScan() async throws {}
    func stopScan() async throws {}
    func connect(_ device: Device) async throws -> GattConnection {
        connectCount += 1
        if let connectError { throw connectError }
        return GattConnection(id: "connection-\(connectCount)", role: role, mtu: 247)
    }
    func disconnect(_ connection: GattConnection) async throws {
        try Task.checkCancellation()
        guard !closed else { throw TransportError.connectionClosed }
        disconnected.append(connection.id)
    }
    func hasCharacteristic(_ connection: GattConnection, characteristic: String) throws -> Bool {
        if let discoveryError { throw discoveryError }
        if characteristic == buttonlessUUID { return buttonless }
        return characteristic == controlUUID || packetAvailable
    }
    func subscribe(_ connection: GattConnection, characteristic: String, enabled: Bool) async throws {
        if let subscribeError { throw subscribeError }
        if enabled { subscriptions[connection.id] = characteristic }
    }
    func read(_ connection: GattConnection, characteristic: String) async throws -> Data { Data() }
    func write(_ connection: GattConnection, characteristic: String, data: Data, withResponse: Bool) async throws {
        writeCount += 1
        subscriptionsAtWrite.append(subscriptions[connection.id] ?? "")
        guard subscriptions[connection.id] == characteristic else { throw TransportError.notificationStateMismatch }
        if let writeError { throw writeError }
        if connectCount == 1 {
            XCTAssertEqual(data, Data([1]))
            XCTAssertTrue(withResponse)
            if disconnectAfterButtonlessWrite {
                onEvent?(.disconnected(connectionID: connection.id, reason: "entered bootloader"))
            }
        } else {
            if holdsTransferWrite {
                try await withTaskCancellationHandler {
                    try await withCheckedThrowingContinuation { held = $0; onTransferWrite?() }
                } onCancel: { Task { @MainActor in await self.close() } }
            }
            onTransferWrite?()
            if !suppressReply { onEvent?(.notification(connectionID: connection.id, characteristic: characteristic, value: Data([0x60, 0x01, 0x01]), deviceTimeMs: nil)) }
            if disconnectAfterReply { onEvent?(.disconnected(connectionID: connection.id, reason: "rebooted")) }
        }
    }
    func close() async { closed = true; held?.resume(throwing: TransportError.connectionClosed); held = nil }
}

private final class FakeDfuTransfer: R1FirmwareTransferProtocol, @unchecked Sendable {
    var received = 0
    var written = false
    var cancelled = false
    var noticePending = true
    var responseTimeoutMs: UInt64?
    private var deadline: UInt64?
    private var timedOut = false
    func cancel() throws { cancelled = true }
    func drainEvents() throws -> [R1DfuEvent] { [] }
    func drainNotices() throws -> [R1DfuNotice] {
        guard noticePending else { return [] }; noticePending = false
        return [R1DfuNotice(kind: .resume, label: "R1_DFU_RESUME", summary: "Resuming", atMs: 1)]
    }
    func nextWrite(nowMs: UInt64) throws -> R1DfuWrite? {
        if let deadline, nowMs >= deadline, received == 0 { timedOut = true }
        guard !written else { return nil }
        written = true
        return R1DfuWrite(ticket: 1, characteristic: controlUUID, data: Data([1]), withResponse: true)
    }
    func notification(bytes: Data, nowMs: UInt64) throws -> Bool { received += 1; return true }
    func progress() throws -> R1DfuProgress {
        let phase: R1DfuPhase = timedOut ? .failed : (cancelled ? .cancelled : (received > 0 ? .complete : .configure))
        return R1DfuProgress(phase: phase, application: false, offset: 0, total: 1, attempt: 0,
                             readyAtMs: 0, deadlineMs: deadline, error: timedOut ? "R1 response timeout" : nil, errorCode: nil)
    }
    func writeCompleted(ticket: UInt64, error: String?, nowMs: UInt64) throws -> Bool {
        deadline = responseTimeoutMs.map { nowMs + $0 }
        return true
    }
}
