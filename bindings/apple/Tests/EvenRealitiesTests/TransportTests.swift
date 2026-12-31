import XCTest
@testable import EvenRealities
import EvenRealitiesTesting

final class TransportTests: XCTestCase {
    @MainActor
    func testNotificationHistoryRestoresIntoSharedSession() async throws {
        let client = EvenRealitiesClient(transport: RecordingTransport())
        let begin = try client.notificationHostEvent(operation: "begin", payload: #"{"recentNotifications":[{"id":31,"timeMs":1700000000000,"appName":"Message","title":"Hello","message":"Example"}],"lastNotificationId":31,"acknowledgedSequence":0,"preferences":{"enabled":false,"autoDisplay":false,"avoidDisturb":true,"durationSec":12,"forwardIncoming":false,"emulator":true}}"#)
        let result = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(begin.utf8)) as? [String: Any])
        let owner = try XCTUnwrap(result["owner"] as? NSNumber)
        _ = try client.notificationHostEvent(operation: "drained", payload: "{\"owner\":\(owner),\"events\":[]}")
        let snapshot = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(client.notificationSnapshotJSON().utf8)) as? [String: Any])
        let records = try XCTUnwrap(snapshot["recentNotifications"] as? [[String: Any]])
        XCTAssertEqual(records.first?["id"] as? Int, 31)
        XCTAssertEqual(records.first?["title"] as? String, "Hello")
        XCTAssertEqual(snapshot["captureCursor"] as? Int, 0)
        let preferences = try XCTUnwrap(snapshot["notificationPrefs"] as? [String: Any])
        XCTAssertEqual(preferences["enabled"] as? Bool, false)
        XCTAssertEqual(preferences["autoDisplay"] as? Bool, false)
        XCTAssertEqual(preferences["durationSec"] as? Int, 12)
        await client.close()
        let standalone = CompanionSession()
        _ = try standalone.notificationHostEvent(operation: "begin", payloadJson: #"{"preferences":{"enabled":false,"durationSec":12}}"#)
        XCTAssertTrue(standalone.drainEffects().isEmpty, "Restoring preferences must not issue a device write")
        standalone.shutdown()
    }

    func testSharedSettingsOptionsAndManualLanguageValidation() {
        XCTAssertEqual(settingOptions(name: "language").first { $0.label == "한국어" }?.code, 8)
        XCTAssertEqual(settingOptions(name: "dashboard").first { $0.label == "Never" }?.code, 65365)
        for input in ["", "1.5", "-1", "256", "abc", "١"] { XCTAssertNil(parseLanguageCode(text: input)) }
        XCTAssertEqual(parseLanguageCode(text: "0"), 0)
        XCTAssertEqual(parseLanguageCode(text: "255"), 255)
    }

    func testRestoringQuicklistDoesNotSendDeviceCommands() throws {
        let session = CompanionSession()
        defer { session.shutdown() }
        try session.performAction(actionId: "action.library.update-quicklist", payloadJson: #"{"items":[{"uid":123,"title":"Milk","completed":false,"timestamp":1700000000000}]}"#)
        XCTAssertTrue(session.drainEffects().isEmpty, "Restoring local items must not transmit or connect")
        XCTAssertThrowsError(try session.performAction(actionId: "action.library.update-quicklist", payloadJson: #"{"items":[{"uid":123,"title":"Milk","completed":false},{"uid":123,"title":"Duplicate","completed":true}]}"#))
        XCTAssertTrue(session.drainEffects().isEmpty)
    }

    @MainActor
    func testDiscoveredGattInventoryIsPublishedAndClearedOnDisconnect() async {
        let transport = RecordingTransport()
        let client = EvenRealitiesClient(transport: transport)
        let device = Device(id: "left", name: "Even G2_S21_L_0201", role: .left)
        client.connect(device)
        let deadline = Date().addingTimeInterval(2)
        while client.discoveredGatt[.left] == nil && Date() < deadline { await Task.yield() }
        XCTAssertEqual(client.discoveredGatt[.left]?["service"], ["notify", "write"])
        client.disconnect(.left)
        while client.discoveredGatt[.left] != nil && Date() < deadline { await Task.yield() }
        XCTAssertNil(client.discoveredGatt[.left])
        await client.close()
    }

    @MainActor
    func testGattInventoryIsClearedOnUnexpectedTransportLoss() async {
        let transport = RecordingTransport()
        let client = EvenRealitiesClient(transport: transport)
        client.connect(Device(id: "left", name: "Even G2_S21_L_0201", role: .left))
        let deadline = Date().addingTimeInterval(2)
        while client.discoveredGatt[.left] == nil && Date() < deadline { await Task.yield() }
        XCTAssertNotNil(client.discoveredGatt[.left])
        transport.onEvent?(.disconnected(connectionID: "left", reason: "link lost", retryable: false))
        XCTAssertNil(client.discoveredGatt[.left])
        await client.close()
    }

    @MainActor
    func testFirmwareVerificationRejectsUnfinishedTransferWithoutConnecting() async {
        let transport = RecordingTransport()
        let client = EvenRealitiesClient(transport: transport)
        do {
            try await client.reconnectG2AndVerifyInstallation(timeout: 0.1)
            XCTFail("An unfinished transfer must not verify")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("not completed"))
        }
        XCTAssertEqual(transport.connectionCount, 0)
        await client.close()
    }

    @MainActor
    func testDedicatedFirmwareInstallRejectsInvalidBundleWithoutConnecting() async {
        let transport = RecordingTransport()
        let client = EvenRealitiesClient(transport: transport)
        client.startG2FirmwareInstall(role: .right, deviceId: "g2_r", version: "2.5.1.12", bundle: Data([1, 2, 3]))
        XCTAssertNotNil(client.error)
        XCTAssertEqual(transport.connectionCount, 0)
        await client.close()
    }

    func testG2FirmwareInstallRejectsRingWithoutTransportEffects() throws {
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let url = URL(fileURLWithPath: root + "/g2/2.5.1.12/bundle.bin")
        guard FileManager.default.fileExists(atPath: url.path) else { throw XCTSkip("Pinned G2 firmware fixture is not installed.") }
        let session = CompanionSession()
        defer { session.shutdown() }
        do {
            try session.startG2FirmwareInstall(role: .r1, deviceId: "r1", version: "2.5.1.12", bundle: Data(contentsOf: url))
            XCTFail("A ring cannot be the target of a G2 update")
        } catch SdkError.InvalidInput(let detail) { XCTAssertEqual(detail, "select a G2 lens") }
        XCTAssertTrue(session.drainEffects().isEmpty)
    }

    func testFirmwareResetCancelsQueuedInstallAndRejectsStaleConnect() throws {
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let url = URL(fileURLWithPath: root + "/g2/2.5.1.12/bundle.bin")
        guard FileManager.default.fileExists(atPath: url.path) else { throw XCTSkip("Pinned G2 firmware fixture is not installed.") }
        let session = CompanionSession()
        defer { session.shutdown() }
        try session.startScan()
        try session.reportDiscovered(role: .g2Right, deviceId: "g2_r", name: "Even G2_S21_R_0201", rssi: -30)
        _ = session.drainEffects()
        try session.startG2FirmwareInstall(role: .g2Right, deviceId: "g2_r", version: "2.5.1.12", bundle: Data(contentsOf: url))
        let effects = session.drainEffects()
        let connect = try XCTUnwrap(effects.first { $0.kind == .connect && $0.firmwareProfile })
        try session.performAction(actionId: "action.glassapps.clear-ota-state", payloadJson: "{}")
        XCTAssertNil(session.snapshot().g2OtaPhase)
        XCTAssertNil(session.snapshot().g2OtaError)
        _ = session.drainEffects()
        try session.startG2FirmwareInstall(role: .g2Right, deviceId: "g2_r", version: "2.5.1.12", bundle: Data(contentsOf: url))
        let replacement = try XCTUnwrap(session.drainEffects().first { $0.kind == .connect && $0.firmwareProfile })
        XCTAssertNotEqual(replacement.generation, connect.generation)
        try session.reportConnected(role: .g2Right, generation: connect.generation, mtu: 247)
        XCTAssertFalse(session.drainEffects().contains { $0.kind == .subscribe || $0.kind == .write })
        XCTAssertNotNil(session.snapshot().g2OtaPhase)
    }

    func testRawCharacteristicPreflightAndOfflineSend() throws {
        let session = CompanionSession()
        defer { session.shutdown() }
        for characteristic in ["5401", "00000000-0000-0000-0000-000000000000", "bae80012-4f05-4503-8e65-3af1f7329d1f"] {
            do { _ = try validateRawCharacteristic(role: .g2Right, characteristic: characteristic); XCTFail("Invalid raw characteristic accepted") }
            catch SdkError.InvalidInput(let detail) { XCTAssertEqual(detail, "unknown_characteristic") }
            do { try session.sendRaw(role: .g2Right, characteristic: characteristic, data: Data([1]), withResponse: false); XCTFail("Offline write accepted") }
            catch SdkError.InvalidState(let detail) { XCTAssertEqual(detail, "device is not ready") }
        }
        XCTAssertTrue(session.drainEffects().isEmpty)
        XCTAssertEqual(try validateRawCharacteristic(role: .g2Right, characteristic: "00002A00-0000-1000-8000-00805F9B34FB"), "00002a00-0000-1000-8000-00805f9b34fb")
    }

    func testConsoleHexUsesSharedParserAndRejectsInvalidBytes() throws {
        XCTAssertEqual(try parseConsoleHex(input: "0A 1b\n02\tFF"), Data([0x0a, 0x1b, 0x02, 0xff]))
        for input in ["", "A", "GG", "0x12", "01:02", "01\u{00a0}02"] {
            XCTAssertThrowsError(try parseConsoleHex(input: input), "Invalid console input accepted")
        }
    }

    func testMockTranslationUsesOriginalExamples() {
        XCTAssertEqual(mockTranslate(text: "Hello", targetLang: "en"), "Hello")
        XCTAssertEqual(mockTranslate(text: "Hello", targetLang: "ja"), "こんにちは")
        XCTAssertEqual(mockTranslate(text: "Hello", targetLang: "ko"), "[Mock KO] Hello")
        XCTAssertEqual(mockTranslate(text: "Hello", targetLang: "zh"), "你好")
        XCTAssertEqual(mockTranslate(text: "   ", targetLang: "en"), "")
    }

    func testMockBriefingAndQuicklistFormatting() {
        let weather = MockWeather(city: "Seoul", condition: "Sunny", tempC: 22)
        let events = [MockCalendarEvent(title: "Design review", time: "10:00-11:00"), MockCalendarEvent(title: "Lunch walk", time: "12:30-13:00"), MockCalendarEvent(title: "Development meeting", time: "15:00-16:00")]
        let briefing = mockBriefingText(weather: weather, events: events)
        XCTAssertTrue(briefing.contains("Seoul"))
        XCTAssertTrue(briefing.contains("22°C"))
        XCTAssertTrue(briefing.contains("Today's events: 3"))
        XCTAssertEqual(mockQuicklistText(items: [MockQuickItem(text: "Water", done: true), MockQuickItem(text: "Walk", done: false)]), "☑ Water\n☐ Walk")
    }

    func testDeviceNamesUseDistinctRoles() {
        XCTAssertEqual(DeviceRole.classify("Even G2_S21_R_0201"), .right)
        XCTAssertEqual(DeviceRole.classify("Even G2_S21_L_0201"), .left)
        XCTAssertEqual(DeviceRole.classify("EVEN R1_000101"), .ring)
        XCTAssertEqual(DeviceRole.classify("S21_L-0201"), .left)
        XCTAssertEqual(DeviceRole.classify("B210_123"), .ring)
        XCTAssertNil(DeviceRole.classify("Unrelated Bluetooth device"))
    }

    func testControlJSONRoundTripsNestedPayload() throws {
        let payload: JSONValue = .object(["state": .array([.bool(true), .number(37), .null, .string("left")])])
        let data = try JSONEncoder().encode(payload)
        XCTAssertEqual(try JSONDecoder().decode(JSONValue.self, from: data), payload)
    }

    @MainActor
    func testRingPairDiagnosticIsRedactedAndCleared() async {
        let transport = RecordingTransport()
        let client = EvenRealitiesClient(transport: transport)
        client.connect(Device(id: "ring", name: "EVEN R1_000101", role: .ring))
        let deadline = Date().addingTimeInterval(2)
        while !client.diagnostics.contains(where: { $0.label == "R1_PAIR_AUTH_TX" }) && Date() < deadline {
            try? await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertTrue(client.diagnostics.contains { $0.label == "R1_PAIR_AUTH_TX" && $0.hex == "[redacted]" })
        client.clearEvents()
        XCTAssertTrue(client.diagnostics.isEmpty)
        await client.close()
    }

    @MainActor
    func testLeftSessionSubscribesControlThenRenderAndRoutesRawEvent() async {
        let transport = RecordingTransport()
        let client = EvenRealitiesClient(transport: transport)
        client.connect(Device(id: "left", name: "Even G2_S21_L_0201", role: .left))
        let deadline = Date().addingTimeInterval(2)
        while transport.subscribed.count < 2 && Date() < deadline { await Task.yield() }
        let control = "00002760-08c2-11e1-9073-0e8ac72e5402"
        let render = "00002760-08c2-11e1-9073-0e8ac72e6402"
        XCTAssertEqual(transport.subscribed, [control, render])
        await client.waitForTransportIdle()
        XCTAssertEqual(client.snapshot.links.first { $0.role == .g2Left }?.phase, .ready)
        let payload = Data(repeating: 0, count: 205)
        transport.onEvent?(.notification(connectionID: "left", characteristic: render, value: payload, deviceTimeMs: nil))
        await client.waitForTransportIdle()
        XCTAssertTrue(client.events.contains { $0.role == .g2Left && $0.characteristic == render && $0.payload == payload })
        client.disconnect(.left)
        await client.waitForTransportIdle()
        let count = client.events.count
        transport.onEvent?(.notification(connectionID: "left", characteristic: render, value: payload, deviceTimeMs: nil))
        await client.waitForTransportIdle()
        XCTAssertEqual(client.events.count, count)
        await client.close()
    }

    func testSafeTransportFailuresKeepTimeoutCodesWithoutFreeText() {
        XCTAssertEqual(safeTransportFailure(BluetoothOperationError.writeTimeout).code, "write_timeout")
        XCTAssertEqual(safeTransportFailure(TransportError.bridge(code: "TIMEOUT", message: "private-token")).code, "transport_timeout")
        XCTAssertEqual(safeTransportDisconnect(BluetoothOperationError.writeTimeout.localizedDescription), "write_timeout")
        XCTAssertEqual(safeTransportDisconnect("private-token"), "connection_lost")
        let untrusted = NSError(domain: "private-token", code: 7, userInfo: [NSLocalizedDescriptionKey: "private-token"])
        let failure = safeTransportFailure(untrusted)
        XCTAssertEqual(failure.code, "transport_error")
        XCTAssertFalse(failure.message.contains("private-token"))
    }

    @MainActor
    func testTransportFailureNeverExposesServerOrFrameworkMessage() async {
        let transport = RecordingTransport()
        transport.subscribeError = TransportError.bridge(code: "unexpected-secret-code", message: "private-token-in-error")
        let client = EvenRealitiesClient(transport: transport)
        client.connect(Device(id: "left", name: "Even G2_S21_L_0201", role: .left))
        await client.waitForTransportIdle()
        let link = client.snapshot.links.first { $0.role == .g2Left }
        XCTAssertEqual(link?.phase, .failed)
        XCTAssertEqual(link?.error, "bridge_error")
        let published = String(describing: client.snapshot) + String(describing: client.diagnostics) + (client.error ?? "")
        XCTAssertFalse(published.contains("private-token-in-error"))
        XCTAssertFalse(published.contains("unexpected-secret-code"))
        await client.close()
    }

    @MainActor
    func testSessionSubscribesControlAndFileBeforeWritingAuthentication() async {
        let subscribed = expectation(description: "control and file subscriptions")
        subscribed.expectedFulfillmentCount = 2
        let transport = RecordingTransport()
        transport.onSubscribe = { subscribed.fulfill() }
        let client = EvenRealitiesClient(transport: transport)
        client.connect(Device(id: "right", name: "Even G2_S21_R_0201", role: .right))
        await fulfillment(of: [subscribed], timeout: 3)
        XCTAssertEqual(transport.subscribed, [
            "00002760-08c2-11e1-9073-0e8ac72e5402",
            "00002760-08c2-11e1-9073-0e8ac72e7402",
        ])
        let deadline = Date().addingTimeInterval(2)
        while !client.diagnostics.contains(where: { $0.label == "G2_AUTH_TX" }) && Date() < deadline {
            try? await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertTrue(client.diagnostics.contains { $0.label == "G2_AUTH_TX" && $0.hex == "[redacted]" })
        client.clearEvents()
        XCTAssertTrue(client.diagnostics.isEmpty)
        await client.close()
        XCTAssertTrue(transport.closed)
    }
}

@MainActor
private final class RecordingTransport: GattInventoryTransport {
    var onEvent: ((TransportEvent) -> Void)?
    var onSubscribe: (() -> Void)?
    var subscribeError: Error?
    var subscribed: [String] = []
    var closed = false
    var connectionCount = 0

    func characteristicInventory(_ connection: GattConnection) throws -> [String: [String]] { ["service": ["notify", "write"]] }
    func startScan() async throws {}
    func stopScan() async throws {}
    func connect(_ device: Device) async throws -> GattConnection { connectionCount += 1; return GattConnection(id: device.id, role: device.role, mtu: 247) }
    func disconnect(_ connection: GattConnection) async throws {}
    func subscribe(_ connection: GattConnection, characteristic: String, enabled: Bool) async throws {
        subscribed.append(characteristic)
        if let subscribeError { throw subscribeError }
        onSubscribe?()
    }
    func read(_ connection: GattConnection, characteristic: String) async throws -> Data { Data() }
    func write(_ connection: GattConnection, characteristic: String, data: Data, withResponse: Bool) async throws {}
    func close() async { closed = true }
}
