#if os(macOS)
import Combine
import XCTest
@testable import EvenRealities
import EvenRealitiesTesting

@MainActor
final class BridgeTransportTests: XCTestCase {
    func testSwiftSessionScansAndConnectsAllFirmwarePeers() async throws { try await runFirmwareSession(wake: true, tickets: false) }
    func testOverlappingSettingsUseFirmwareQueue() async throws { try await runFirmwareSession(wake: false, tickets: false) }
    func testIndividualSettingsAwaitMatchingFirmwareAcknowledgements() async throws { try await runFirmwareSession(wake: false, tickets: true) }
    func testWakeAfterQueuedSettingsAndRestoredSilentMode() async throws { try await runFirmwareSession(wake: true, tickets: false, settingsBeforeWake: true) }

    func testModeledOfflinePairingRequiresAdvertisedCapability() async throws {
        guard let executable = ProcessInfo.processInfo.environment["EVEN_TEST_HOST"], !executable.isEmpty else { throw XCTSkip("Set EVEN_TEST_HOST to run firmware pairing.") }
        let process = Process(); process.executableURL = URL(fileURLWithPath: executable)
        let output = Pipe(); process.standardOutput = output; process.standardError = FileHandle.nullDevice
        try process.run()
        defer { if process.isRunning { process.terminate(); process.waitUntilExit() } }
        var line = Data()
        while line.count < 65_536 {
            let byte = output.fileHandleForReading.readData(ofLength: 1)
            guard !byte.isEmpty else { throw NSError(domain: "FirmwareTestHost", code: 1) }
            if byte[0] == 10 { break }; line.append(byte)
        }
        let startup = try JSONDecoder().decode(Startup.self, from: line)
        let transport = try EmulatorTransport(url: startup.url, token: startup.token)
        let client = EvenRealitiesClient(transport: transport)
        client.performAction("action.devices.start-offline-pairing", payload: #"{"modeled":true}"#)
        await waitForSnapshot(client, description: "modeled firmware pairing", timeout: 120) {
            [.complete, .failed, .partial].contains($0.offlinePairing.phase)
        }
        XCTAssertTrue(transport.verifiedFirmwareMetadata)
        XCTAssertTrue(transport.capabilities.modeledRingBinding)
        XCTAssertEqual(client.snapshot.offlinePairing.phase, .complete, client.snapshot.offlinePairing.status)
        XCTAssertTrue(client.snapshot.offlinePairing.g2Ready)
        XCTAssertTrue(client.snapshot.offlinePairing.r1Ready)
        XCTAssertTrue(client.snapshot.ringOwnership.linkedToGlasses)
        await client.close()
    }

    func testDedicatedG2InstallTracksClockAndWriteFailures() async throws {
        guard ProcessInfo.processInfo.environment["EVEN_G2_INSTALL_TEST"] == "1",
              let executable = ProcessInfo.processInfo.environment["EVEN_TEST_HOST"], !executable.isEmpty else {
            throw XCTSkip("Set EVEN_G2_INSTALL_TEST=1 and EVEN_TEST_HOST for the firmware install integration test.")
        }
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let bundle = try Data(contentsOf: URL(fileURLWithPath: root + "/g2/2.5.1.12/bundle.bin"))
        let process = Process()
        process.executableURL = URL(fileURLWithPath: executable)
        process.arguments = [#"{"g2DualFirmware":true,"g2OtaReboot":true}"#]
        let output = Pipe(); process.standardOutput = output; process.standardError = FileHandle.nullDevice
        try process.run()
        defer { if process.isRunning { process.terminate(); process.waitUntilExit() } }
        var line = Data()
        while line.count < 65_536 {
            let byte = output.fileHandleForReading.readData(ofLength: 1)
            guard !byte.isEmpty else { throw NSError(domain: "FirmwareTestHost", code: 1) }
            if byte[0] == 10 { break }
            line.append(byte)
        }
        let startup = try JSONDecoder().decode(Startup.self, from: line)
        let control = EmulatorControl(url: startup.controlUrl, token: startup.controlToken)
        let transport = try EmulatorTransport(url: startup.url, token: startup.token)
        let client = EvenRealitiesClient(transport: transport)
        defer { Task { await client.close() } }
        client.startScan()
        await waitForSnapshot(client, description: "three firmware advertisements", timeout: 30) { $0.devices.count == 3 }
        let devices = client.snapshot.devices
        XCTAssertEqual(devices.count, 3)
        client.stopScan()
        for device in devices { client.connect(Device(id: device.deviceId, name: device.name, role: DeviceRole(coreRole: device.role), rssi: Int(device.rssi))) }
        await waitForSnapshot(client, description: "three authenticated firmware roles", timeout: 90) { $0.links.filter { $0.phase == .ready }.count == 3 }
        guard let right = client.snapshot.links.first(where: { $0.role == .g2Right && $0.phase == .ready }) else { return XCTFail("G2 right never became ready") }
        let marker = try await control.command("last_event_seq")
        client.startG2FirmwareInstall(role: .right, deviceId: right.deviceId, version: "2.5.1.12", bundle: bundle)
        let deadline = Date().addingTimeInterval(3_600)
        var nextProgress = Date.distantPast
        while Date() < deadline && !["Complete", "Failed", "Cancelled"].contains(client.snapshot.g2OtaPhase ?? "") {
            if Date() >= nextProgress {
                let state = client.snapshot
                let progress = "firmware phase=\(state.g2OtaPhase ?? "waiting") component=\(state.g2OtaComponent + 1)/\(state.g2OtaComponentCount) offset=\(state.g2OtaOffset) clockFallback=\(client.clockFallbackReason ?? "none")\n"
                FileHandle.standardError.write(Data(progress.utf8))
                nextProgress = Date().addingTimeInterval(30)
            }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        let phase = client.snapshot.g2OtaPhase ?? "missing"
        let eventResult = try await control.command("events", params: ["since": marker, "limit": .number(100_000)])
        guard case .array(let events) = eventResult else { throw TransportError.invalidResponse }
        let count = events.filter { entry in
            guard case .object(let object) = entry else { return false }
            return object["device"] == .string("g2") && object["kind"] == .string("wire_out")
        }.count
        XCTAssertGreaterThan(count, 0, "No firmware output while installing")
        XCTAssertEqual(phase, "Complete", "OTA failed: \(client.snapshot.g2OtaError ?? "none"); component: \(client.snapshot.g2OtaComponent + 1)/\(client.snapshot.g2OtaComponentCount), offset: \(client.snapshot.g2OtaOffset); clock fallback: \(client.clockFallbackReason ?? "none"); lifecycle: \(client.lifecycleMarkers); transport: \(transport.diagnostics.map(\.kind)); timed out command: \(transport.timedOutCommand ?? "none")")
        XCTAssertNil(client.clockFallbackReason, "Device clock fell back during firmware installation")
        if phase == "Complete" {
            try await client.reconnectG2AndVerifyInstallation(timeout: 240)
            XCTAssertEqual(client.snapshot.g2Installation?.status, .confirmed, "Transfer complete but installed version was not confirmed")
        }
        await client.close()
    }

    private func runFirmwareSession(wake: Bool, tickets: Bool, settingsBeforeWake: Bool = false) async throws {
        guard let executable = ProcessInfo.processInfo.environment["EVEN_TEST_HOST"], !executable.isEmpty else {
            throw XCTSkip("Set EVEN_TEST_HOST to the built firmware test host to run this integration test.")
        }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: executable)
        let output = Pipe()
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        try process.run()
        defer { if process.isRunning { process.terminate(); process.waitUntilExit() } }
        var line = Data()
        while line.count < 65_536 {
            let byte = output.fileHandleForReading.readData(ofLength: 1)
            guard !byte.isEmpty else { throw NSError(domain: "FirmwareTestHost", code: 1) }
            if byte[0] == 10 { break }
            line.append(byte)
        }
        let startup = try JSONDecoder().decode(Startup.self, from: line)
        let control = EmulatorControl(url: startup.controlUrl, token: startup.controlToken)
        let unauthorized = try EmulatorTransport(url: startup.url, token: "invalid-test-token")
        do { try await unauthorized.startScan(); XCTFail("Bridge accepted an invalid token") }
        catch { /* WebSocket authentication failure must not create a usable scan. */ }
        await unauthorized.close()
        let transport = try EmulatorTransport(url: startup.url, token: startup.token)
        let client = EvenRealitiesClient(transport: transport)
        defer { Task { await client.close() } }

        client.startScan()
        await waitForSnapshot(client, description: "three emulator advertisements", timeout: 30) { $0.devices.count == 3 }
        let devices = client.snapshot.devices
        XCTAssertEqual(Set(devices.map(\.role)), Set([.g2Right, .g2Left, .r1]))
        client.stopScan()
        for device in devices {
            client.connect(Device(id: device.deviceId, name: device.name, role: DeviceRole(coreRole: device.role), rssi: Int(device.rssi)))
        }
        await waitForSnapshot(client, description: "three ready roles", timeout: 90) { snapshot in
            snapshot.links.filter { $0.phase == .ready }.count == 3
        }
        XCTAssertEqual(client.snapshot.links.filter { $0.phase == .ready }.count, 3)
        let diagnostics = client.diagnostics
        XCTAssertTrue(diagnostics.contains { $0.label == "G2_AUTH_TX" })
        XCTAssertTrue(diagnostics.contains { $0.label == "R1_PAIR_AUTH_TX" })
        XCTAssertTrue(diagnostics.allSatisfy { $0.hex == "[redacted]" })
        XCTAssertFalse(String(reflecting: diagnostics).contains(startup.token))
        XCTAssertFalse(String(reflecting: client.snapshot).contains(startup.token))
        client.clearEvents()
        XCTAssertTrue(client.diagnostics.isEmpty)

        if !wake || settingsBeforeWake {
            // These calls deliberately overlap. The public wrapper must enqueue
            // G2 settings and wait for each firmware ACK before sending the next.
            if tickets {
                async let brightness = client.applySetting("action.settings.g2-set-brightness", payload: #"{"level":80}"#)
                async let silent = client.applySetting("action.settings.g2-set-silent-mode", payload: #"{"enabled":true}"#)
                async let wear = client.applySetting("action.settings.g2-set-wear-detection", payload: #"{"enabled":true}"#)
                let results = try await [brightness, silent, wear]
                XCTAssertEqual(results.map(\.label), ["G2_BRIGHTNESS_TX", "G2_SILENT_TX", "G2_WEAR_TX"])
                XCTAssertTrue(results.allSatisfy(\.ok))
            } else {
                client.performAction("action.settings.g2-set-brightness", payload: #"{"level":80}"#)
                client.performAction("action.settings.g2-set-silent-mode", payload: #"{"enabled":true}"#)
                client.performAction("action.settings.g2-set-wear-detection", payload: #"{"enabled":true}"#)
                XCTAssertNil(client.error)
            }
            let settingsDeadline = Date().addingTimeInterval(45)
            while Date() < settingsDeadline {
                let settings = client.deviceSettings
                if !settings.pending && settings.brightness == 80 && settings.silentMode == true && settings.wearDetection == true { break }
                try await Task.sleep(nanoseconds: 50_000_000)
            }
            XCTAssertEqual(client.deviceSettings.brightness, 80)
            XCTAssertEqual(client.deviceSettings.silentMode, true)
            XCTAssertEqual(client.deviceSettings.wearDetection, true)
            XCTAssertFalse(client.deviceSettings.pending)
            XCTAssertEqual(client.deviceSettings.busyRejections, 0)
        }

        let commands = try await control.command("bridge_commands")
        guard case .array(let entries) = commands else { return XCTFail("Expected bridge commands") }
        let counts = entries.reduce(into: [String: Int]()) { result, entry in
            guard case .object(let values) = entry, case .string(let type) = values["type"] else { return }
            result[type, default: 0] += 1
        }
        XCTAssertEqual(counts["connect"], 3)
        XCTAssertEqual(counts["subscribe"], 5)
        let events = try await control.command("events", params: ["limit": .number(100_000)])
        guard case .array(let frames) = events else { return XCTFail("Expected firmware events") }
        let kinds = Set(frames.compactMap { entry -> String? in
            guard case .object(let fields) = entry, case .string(let device) = fields["device"], case .string(let kind) = fields["kind"] else { return nil }
            return "\(device)/\(kind)"
        })
        XCTAssertTrue(kinds.contains("g2/wire_in"))
        XCTAssertTrue(kinds.contains("g2/wire_out"))
        XCTAssertTrue(kinds.contains("r1/wire_in"))
        XCTAssertTrue(kinds.contains("r1/wire_out"))

        if !wake { await client.close(); return }
        if settingsBeforeWake {
            // The firmware turns silent mode on only after its screen has closed. An "off" that arrives earlier is
            // acknowledged and then lost, so wait for each state in the firmware's own settings log.
            try await waitForFirmwareLog(control, since: 0, "silent_mode_switch: 1")
            let marker = try await control.command("last_event_seq")
            guard case .number(let before) = marker else { return XCTFail("Expected an event number") }
            let restored = try await client.applySetting("action.settings.g2-set-silent-mode", payload: #"{"enabled":false}"#)
            XCTAssertTrue(restored.ok)
            XCTAssertEqual(restored.label, "G2_SILENT_TX")
            try await waitForFirmwareLog(control, since: before, "silent_mode_switch: 0")
            // Voice wake is refused while the screen that announces the change is open.
            try await waitForFirmwareLog(control, since: before, "display thread switch display close")
        }

        // Trigger the original firmware's codec path and observe its service-7 wake.
        client.performAction("action.ai.g2-even-ai-set-voice-wake", payload: #"{"enable":true,"sessionId":1,"renode":true,"active":false}"#)
        await client.waitForTransportIdle()
        XCTAssertNil(client.error)
        _ = try await control.command("advance", params: ["ms": .number(500)])
        let wake = expectation(description: "firmware Even AI wake packet")
        let received = client.$events.filter { events in
            events.contains { event in
                guard event.role == .g2Right, event.service == 7,
                      let json = try? decodeEvenAiPacket(payload: event.payload),
                      let object = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any],
                      let ctrl = object["ctrl"] as? [String: Any] else { return false }
                return ctrl["status"] as? Int == 1 && (ctrl["errorCode"] as? Int ?? 0) == 0
            }
        }.prefix(1).sink { _ in wake.fulfill() }
        _ = try await control.command("inject", params: ["device": .string("g2"), "kind": .string("hey_even"), "payload": .object([:])])
        _ = try await control.command("advance", params: ["ms": .number(1_000)])
        await fulfillment(of: [wake], timeout: 30)
        received.cancel()
        await client.close()
    }

    private func waitForFirmwareLog(_ control: EmulatorControl, since: Double, _ text: String) async throws {
        for _ in 0..<40 {
            guard case .array(let events) = try await control.command("events", params: ["since": .number(since), "limit": .number(100_000)]) else {
                return XCTFail("Expected firmware events")
            }
            let found = events.contains { event in
                guard case .object(let fields) = event, fields["kind"] == .string("uart1"), case .object(let data) = fields["data"],
                      case .string(let line) = data["line"] else { return false }
                return line.contains(text)
            }
            if found { return }
            _ = try await control.command("advance", params: ["ms": .number(250)])
        }
        XCTFail("The firmware never logged \(text)")
    }

    private func waitForSnapshot(_ client: EvenRealitiesClient, description: String, timeout: TimeInterval, predicate: @escaping (SessionSnapshot) -> Bool) async {
        if predicate(client.snapshot) { return }
        let ready = expectation(description: description)
        let subscription = client.$snapshot.filter(predicate).prefix(1).sink { _ in ready.fulfill() }
        await fulfillment(of: [ready], timeout: timeout)
        subscription.cancel()
    }
}

private struct Startup: Decodable {
    let url: URL
    let token: String
    let controlUrl: URL
    let controlToken: String
}
#endif
