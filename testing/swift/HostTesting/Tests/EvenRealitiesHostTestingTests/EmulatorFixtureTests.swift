import XCTest
import EvenRealitiesHostTesting
import EvenRealitiesTesting
import EvenRealities

final class EmulatorFixtureTests: XCTestCase {
    @MainActor
    func testFirmwareLeftMicNotificationsRespectSubscriptionAtMtu23() async throws {
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let emulator = try EmulatorFixture(config: ["g2Bundle": .string(root + "/g2/2.5.0.14/bundle.bin"), "g2DualFirmware": .bool(true)])
        defer { emulator.close() }
        let bridge = try emulator.startBridge()
        let transport = try EmulatorTransport(url: bridge.url, token: bridge.token)
        let left = try await transport.connect(Device(id: "g2_l", name: "G2", role: .left))
        let narrow = try await transport.requestMtu(left, mtu: 23)
        XCTAssertEqual(narrow.mtu, 23)
        for (characteristic, code) in [("00002760-08c2-11e1-9073-0e8ac72e5401", "CHARACTERISTIC_NOT_NOTIFIABLE"),
                                       ("bae80013-4f05-4503-8e65-3af1f7329d1f", "CHARACTERISTIC_NOT_AVAILABLE")] {
            do { try await transport.subscribe(narrow, characteristic: characteristic, enabled: true); XCTFail("Invalid subscription accepted") }
            catch TransportError.bridge(let actual, _) { XCTAssertEqual(actual, code) }
        }
        for mtu in [22, 518] {
            do { _ = try await transport.requestMtu(narrow, mtu: mtu); XCTFail("Invalid MTU accepted") }
            catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "INVALID_MTU") }
        }
        let notify = "00002760-08c2-11e1-9073-0e8ac72e6402"
        var notifications: [Data] = []
        var sequences: [UInt64] = []
        transport.onEvent = { event in
            if case .notification(let id, let characteristic, let bytes, _) = event, id == narrow.id, characteristic.lowercased() == notify {
                notifications.append(bytes)
                if let sequence = transport.lastNotificationSequence(for: narrow) { sequences.append(sequence) }
            }
        }
        _ = try await bridge.control.command("g2.auth")
        _ = try await bridge.control.command("g2.createTextPage", params: ["text": .string("Audio"), "containerName": .string("text1"), "x": .number(0), "y": .number(0), "width": .number(300), "height": .number(100), "magic": .number(7)])
        _ = try await bridge.control.command("advance", params: ["ms": .number(500)])
        _ = try await bridge.control.command("g2_send", params: ["sid": .number(224), "flags": .number(32), "payload": .string("080f10669201020801")])
        _ = try await bridge.control.command("advance", params: ["ms": .number(100)])
        let tone: [JSONValue] = Array(repeating: [0, 36, 0, 220], count: 800).flatMap { $0 }.map { .number(Double($0)) }
        let injection: [String: JSONValue] = ["device": .string("g2"), "kind": .string("mic_pcm"), "payload": .object(["lens": .string("left"), "path": .string("i2s0"), "format": .string("pcm16le"), "clear": .bool(true), "data": .array(tone)])]
        _ = try await bridge.control.command("inject", params: injection)
        _ = try await bridge.control.command("advance", params: ["ms": .number(100)])
        try await Task.sleep(nanoseconds: 200_000_000) // Check the unsubscribed observation window.
        XCTAssertTrue(notifications.isEmpty)
        try await transport.subscribe(narrow, characteristic: notify, enabled: true)
        _ = try await bridge.control.command("inject", params: injection)
        _ = try await bridge.control.command("advance", params: ["ms": .number(100)])
        let deadline = Date().addingTimeInterval(120)
        while notifications.isEmpty && Date() < deadline { try await Task.sleep(nanoseconds: 50_000_000) }
        let received = try XCTUnwrap(notifications.first)
        XCTAssertEqual(received.count, 205)
        let sequence = try XCTUnwrap(sequences.first)
        let events = try await bridge.control.command("events", params: ["limit": .number(100_000)])
        guard case .array(let entries) = events else { throw TransportError.invalidResponse }
        let receivedHex = received.map { String(format: "%02x", $0) }.joined()
        XCTAssertTrue(entries.contains { entry in
            guard case .object(let event) = entry, event["seq"] == .number(Double(sequence)), event["device"] == .string("g2"), event["kind"] == .string("wire_out"),
                  case .object(let data) = event["data"] else { return false }
            return data["peer"] == .string("g2_l") && data["hex"] == .string(receivedHex)
        })
        func framed(_ payloadBytes: Int) async throws -> Data {
            let generated = try await bridge.control.command("g2_send", params: ["sid": .number(112), "flags": .number(32), "payload": .string(String(repeating: "00", count: payloadBytes))])
            guard case .object(let object) = generated, case .array(let frames) = object["frames_sent"],
                  case .string(let hex) = frames.first else { throw TransportError.invalidResponse }
            var bytes = Data(); var index = hex.startIndex
            while index < hex.endIndex {
                let next = hex.index(index, offsetBy: 2, limitedBy: hex.endIndex) ?? hex.endIndex
                guard let byte = UInt8(hex[index..<next], radix: 16) else { throw TransportError.invalidResponse }
                bytes.append(byte); index = next
            }
            return bytes
        }
        let frame20 = try await framed(10)
        let frame21 = try await framed(11)
        XCTAssertEqual(frame20.count, 20); XCTAssertEqual(frame21.count, 21)
        let right = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let right23 = try await transport.requestMtu(right, mtu: 23)
        let controlWrite = "00002760-08c2-11e1-9073-0e8ac72e5401"
        let beforeRejected = try await bridge.control.command("last_event_seq")
        do { try await transport.write(right23, characteristic: controlWrite, data: Data(repeating: 0, count: 21), withResponse: false); XCTFail("Oversized write accepted") }
        catch TransportError.payloadTooLarge {}
        do { try await transport.write(right23, characteristic: controlWrite, data: Data([0]), withResponse: true); XCTFail("Unsupported write mode accepted") }
        catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "WRITE_TYPE_NOT_SUPPORTED") }
        let rejectedEvents = try await bridge.control.command("events", params: ["since": beforeRejected, "limit": .number(100_000)])
        guard case .array(let rejected) = rejectedEvents else { throw TransportError.invalidResponse }
        XCTAssertFalse(rejected.contains { entry in
            guard case .object(let event) = entry else { return false }
            return event["device"] == .string("g2") && event["kind"] == .string("wire_in")
        })
        let before = try await bridge.control.command("last_event_seq")
        try await transport.write(right23, characteristic: controlWrite, data: frame20, withResponse: false)
        let right247 = try await transport.requestMtu(right23, mtu: 247)
        try await transport.write(right247, characteristic: controlWrite, data: frame21, withResponse: false)
        let written = try await bridge.control.command("events", params: ["since": before, "limit": .number(100_000)])
        guard case .array(let writes) = written else { throw TransportError.invalidResponse }
        let wireHex = writes.compactMap { entry -> String? in
            guard case .object(let event) = entry, event["device"] == .string("g2"), event["kind"] == .string("wire_in"),
                  case .object(let data) = event["data"], case .string(let hex) = data["hex"] else { return nil }
            return hex
        }
        XCTAssertTrue(wireHex.contains(frame20.map { String(format: "%02x", $0) }.joined()))
        XCTAssertTrue(wireHex.contains(frame21.map { String(format: "%02x", $0) }.joined()))
        await transport.close()
    }

    @MainActor
    func testLeftMicrophoneDoesNotReplayAcrossThreeConnections() async throws {
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let emulator = try EmulatorFixture(config: ["g2Bundle": .string(root + "/g2/2.5.0.14/bundle.bin"), "g2DualFirmware": .bool(true)])
        defer { emulator.close() }
        let bridge = try emulator.startBridge()
        let transport = try EmulatorTransport(url: bridge.url, token: bridge.token)
        let device = Device(id: "g2_l", name: "G2", role: .left)
        let notify = "00002760-08c2-11e1-9073-0e8ac72e6402"
        let write = "00002760-08c2-11e1-9073-0e8ac72e5401"
        var received: [String: [(Data, UInt64)]] = [:]
        var disconnected: Set<String> = []
        transport.onEvent = { event in
            switch event {
            case .notification(let id, let characteristic, let data, _) where characteristic.lowercased() == notify:
                let connection = GattConnection(id: id, role: .left, mtu: 247)
                if let sequence = transport.lastNotificationSequence(for: connection) { received[id, default: []].append((data, sequence)) }
            case .disconnected(let id, _, _): disconnected.insert(id)
            default: break
            }
        }
        let tone: [JSONValue] = Array(repeating: [0, 36, 0, 220], count: 800).flatMap { $0 }.map { .number(Double($0)) }
        let injection: [String: JSONValue] = ["device": .string("g2"), "kind": .string("mic_pcm"), "payload": .object(["lens": .string("left"), "path": .string("i2s0"), "format": .string("pcm16le"), "clear": .bool(true), "data": .array(tone)])]
        func speak(_ link: GattConnection) async throws -> (Data, UInt64) {
            _ = try await bridge.control.command("g2.auth")
            _ = try await bridge.control.command("g2.createTextPage", params: ["text": .string("Audio"), "containerName": .string("text1"), "x": .number(0), "y": .number(0), "width": .number(300), "height": .number(100), "magic": .number(7)])
            _ = try await bridge.control.command("advance", params: ["ms": .number(500)])
            _ = try await bridge.control.command("g2_send", params: ["sid": .number(224), "flags": .number(32), "payload": .string("080f10669201020801")])
            _ = try await bridge.control.command("advance", params: ["ms": .number(100)])
            _ = try await bridge.control.command("inject", params: injection)
            _ = try await bridge.control.command("advance", params: ["ms": .number(100)])
            let deadline = Date().addingTimeInterval(60)
            while received[link.id, default: []].isEmpty && Date() < deadline { try await Task.sleep(nanoseconds: 50_000_000) }
            return try XCTUnwrap(received[link.id]?.first)
        }
        let first = try await transport.connect(device)
        XCTAssertTrue(first.id.hasSuffix("-1"))
        try await transport.subscribe(first, characteristic: notify, enabled: true)
        let one = try await speak(first)
        try await transport.disconnect(first)
        do { try await transport.write(first, characteristic: write, data: Data([1]), withResponse: false); XCTFail("Disconnected write succeeded") }
        catch TransportError.connectionClosed {}
        let firstCount = received[first.id, default: []].count
        let marker = try await bridge.control.command("last_event_seq")
        let second = try await transport.connect(device)
        XCTAssertTrue(second.id.hasSuffix("-2"))
        try await transport.subscribe(second, characteristic: notify, enabled: true)
        let two = try await speak(second)
        XCTAssertGreaterThan(two.1, one.1)
        if case .number(let sequence) = marker { XCTAssertGreaterThan(Double(two.1), sequence) } else { XCTFail("Missing event sequence") }
        XCTAssertEqual(received[first.id, default: []].count, firstCount)
        let third = try await transport.connect(device)
        XCTAssertTrue(third.id.hasSuffix("-3"))
        let deadline = Date().addingTimeInterval(20)
        while !disconnected.contains(second.id) && Date() < deadline { try await Task.sleep(nanoseconds: 50_000_000) }
        XCTAssertTrue(disconnected.contains(second.id))
        do { try await transport.write(second, characteristic: write, data: Data([1]), withResponse: false); XCTFail("Replaced write succeeded") }
        catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "stale_connection") }
        let secondCount = received[second.id, default: []].count
        try await transport.subscribe(third, characteristic: notify, enabled: true)
        let three = try await speak(third)
        XCTAssertEqual(received[second.id, default: []].count, secondCount)
        let output = try await bridge.control.command("events", params: ["limit": .number(100_000)])
        guard case .array(let events) = output else { throw TransportError.invalidResponse }
        for (bytes, sequence) in [one, two, three] {
            let hex = bytes.map { String(format: "%02x", $0) }.joined()
            XCTAssertTrue(events.contains { item in
                guard case .object(let event) = item, event["seq"] == .number(Double(sequence)), event["kind"] == .string("wire_out"), case .object(let data) = event["data"] else { return false }
                return data["peer"] == .string("g2_l") && data["hex"] == .string(hex)
            })
        }
        XCTAssertTrue(transport.diagnostics.isEmpty)
        await transport.close()
        do { try await transport.startScan(); XCTFail("Disposed transport scanned") }
        catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "transport_disposed") }
        do { try await transport.write(third, characteristic: write, data: Data([1]), withResponse: false); XCTFail("Disposed transport wrote") }
        catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "transport_disposed") }
    }

    @MainActor
    func testConcurrentG2AndR1FramesRemainOnTheirOwnConnections() async throws {
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let emulator = try EmulatorFixture(config: ["g2Bundle": .string(root + "/g2/2.5.0.14/bundle.bin"), "r1App": .string(root + "/r1/2.5.0.0005/application.bin"), "r1Dat": .string(root + "/r1/2.5.0.0005/application.dat")])
        defer { emulator.close() }
        let bridge = try emulator.startBridge()
        let transport = try EmulatorTransport(url: bridge.url, token: bridge.token)
        let glasses = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let ring = try await transport.connect(Device(id: "r1", name: "R1", role: .ring))
        let g2Notify = "00002760-08c2-11e1-9073-0e8ac72e5402"
        let r1Notify = "bae80013-4f05-4503-8e65-3af1f7329d1f"
        try await transport.subscribe(glasses, characteristic: g2Notify, enabled: true)
        try await transport.subscribe(ring, characteristic: r1Notify, enabled: true)
        var g2: [(Data, UInt64)] = []; var r1: [(Data, UInt64)] = []
        transport.onEvent = { event in
            if case .notification(let id, let characteristic, let data, _) = event {
                if id == glasses.id && characteristic.lowercased() == g2Notify, let seq = transport.lastNotificationSequence(for: glasses) { g2.append((data, seq)) }
                if id == ring.id && characteristic.lowercased() == r1Notify, data.count >= 13, data[8] == 3, data[9] == 0, data[12] == 8, let seq = transport.lastNotificationSequence(for: ring) { r1.append((data, seq)) }
            }
        }
        let g2Frames = try g2DeviceAuthFrames(magic: 21, mtu: 247, sequence: 21)
        let g2Frame = try XCTUnwrap(g2Frames.first)
        XCTAssertEqual(g2Frames.count, 1)
        let ringFrame = try r1CommandFrame(module: 1, command: 0, subcommand: 8, payload: Data([1]), serial: 3, status: 0)
        let marker = try await bridge.control.command("last_event_seq")
        async let first: Void = transport.write(glasses, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: g2Frame, withResponse: false)
        async let second: Void = transport.write(ring, characteristic: "bae80012-4f05-4503-8e65-3af1f7329d1f", data: ringFrame, withResponse: false)
        _ = try await (first, second)
        _ = try await bridge.control.command("advance", params: ["ms": .number(1_000)])
        let deadline = Date().addingTimeInterval(120)
        while (g2.count < 2 || r1.isEmpty) && Date() < deadline { try await Task.sleep(nanoseconds: 50_000_000) }
        XCTAssertEqual(g2.count, 2); XCTAssertEqual(r1.count, 1)
        XCTAssertEqual(try g2.map { try decodeG2DeviceAuth(frames: [$0.0]).secAuth }, [false, true])
        let expectedRing = try r1CommandFrame(module: 1, command: 0, subcommand: 8, payload: Data([0]), serial: 3, status: 3)
        XCTAssertEqual(r1.first?.0, expectedRing)
        let output = try await bridge.control.command("events", params: ["since": marker, "limit": .number(100_000)])
        guard case .array(let events) = output else { throw TransportError.invalidResponse }
        for (peer, bytes) in [("g2_r", g2Frame), ("r1", ringFrame)] {
            let hex = bytes.map { String(format: "%02x", $0) }.joined()
            XCTAssertTrue(events.contains { entry in
                guard case .object(let event) = entry, event["kind"] == .string("wire_in"), case .object(let data) = event["data"] else { return false }
                return data["peer"] == .string(peer) && data["hex"] == .string(hex)
            })
        }
        for (peer, entries) in [("g2_r", g2), ("r1", r1)] {
            for (bytes, sequence) in entries {
                let hex = bytes.map { String(format: "%02x", $0) }.joined()
                XCTAssertTrue(events.contains { entry in
                    guard case .object(let event) = entry, event["kind"] == .string("wire_out"), event["seq"] == .number(Double(sequence)), case .object(let data) = event["data"] else { return false }
                    return data["peer"] == .string(peer) && data["hex"] == .string(hex)
                })
            }
        }
        let snapshot = try await bridge.control.command("snapshot")
        guard case .object(let state) = snapshot, case .object(let glassesState) = state["g2"] else { throw TransportError.invalidResponse }
        XCTAssertEqual(glassesState["auth"], .bool(true))
        XCTAssertTrue(transport.diagnostics.isEmpty)
        await transport.close()
    }

    @MainActor
    func testFirmwareRingPairAckMatchesExactSharedCodecBytes() async throws {
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let emulator = try EmulatorFixture(config: ["r1App": .string(root + "/r1/2.5.0.0005/application.bin"), "r1Dat": .string(root + "/r1/2.5.0.0005/application.dat")])
        defer { emulator.close() }
        let bridge = try emulator.startBridge()
        let transport = try EmulatorTransport(url: bridge.url, token: bridge.token)
        let link = try await transport.connect(Device(id: "r1", name: "R1", role: .ring))
        let notify = "bae80013-4f05-4503-8e65-3af1f7329d1f"
        let write = "bae80012-4f05-4503-8e65-3af1f7329d1f"
        try await transport.subscribe(link, characteristic: notify, enabled: true)
        var actual: Data?
        var actualSequence: UInt64?
        transport.onEvent = { event in
            if case .notification(let id, let characteristic, let bytes, _) = event, id == link.id, characteristic.lowercased() == notify,
               bytes.count >= 13, bytes[8] == 9, bytes[9] == 0, bytes[12] == 8 {
                actual = bytes
                actualSequence = transport.lastNotificationSequence(for: link)
            }
        }
        let request = try r1CommandFrame(module: 1, command: 0, subcommand: 8, payload: Data([1]), serial: 9, status: 0)
        try await transport.write(link, characteristic: write, data: request, withResponse: false)
        _ = try await bridge.control.command("advance", params: ["ms": .number(1_000)])
        let deadline = Date().addingTimeInterval(30)
        while actual == nil && Date() < deadline { try await Task.sleep(nanoseconds: 50_000_000) }
        let expected = try r1CommandFrame(module: 1, command: 0, subcommand: 8, payload: Data([0]), serial: 9, status: 3)
        XCTAssertEqual(actual, expected, "Full firmware response, including CRC fields, must match the shared codec")
        XCTAssertEqual(transport.malformedMessageCount, 0, "No malformed server messages were reported during pairing")
        XCTAssertTrue(transport.diagnostics.isEmpty)
        let sequence = try XCTUnwrap(actualSequence)
        let events = try await bridge.control.command("events", params: ["limit": .number(100_000)])
        guard case .array(let entries) = events else { throw TransportError.invalidResponse }
        let expectedHex = expected.map { String(format: "%02x", $0) }.joined()
        XCTAssertTrue(entries.contains { entry in
            guard case .object(let event) = entry, event["seq"] == .number(Double(sequence)), event["device"] == .string("r1"), event["kind"] == .string("wire_out"),
                  case .object(let data) = event["data"] else { return false }
            return data["hex"] == .string(expectedHex)
        })
        await transport.close()
    }

    @MainActor
    func testFirmwareGattDeviceNameReadAndNotifyReadRejection() async throws {
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let emulator = try EmulatorFixture(config: ["g2Bundle": .string(root + "/g2/2.5.0.14/bundle.bin")])
        defer { emulator.close() }
        let bridge = try emulator.startBridge()
        let transport = try EmulatorTransport(url: bridge.url, token: bridge.token)
        let link = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let name = try await transport.read(link, characteristic: "00002A00-0000-1000-8000-00805F9B34FB")
        XCTAssertEqual(String(data: name, encoding: .utf8), "Even G2_S21_R_0201")
        let lowerName = try await transport.read(link, characteristic: "00002a00-0000-1000-8000-00805f9b34fb")
        XCTAssertEqual(name, lowerName)
        do { _ = try await transport.read(link, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5402"); XCTFail("Notify characteristic was readable") }
        catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "CHARACTERISTIC_NOT_READABLE") }
        let notify = "00002760-08c2-11e1-9073-0e8ac72e5402"
        let write = "00002760-08c2-11e1-9073-0e8ac72e5401"
        try await transport.subscribe(link, characteristic: notify, enabled: true)
        var notifications: [(Data, UInt64)] = []
        transport.onEvent = { event in
            if case .notification(let id, let characteristic, let bytes, _) = event,
               id == link.id, characteristic.lowercased() == notify,
               let sequence = transport.lastNotificationSequence(for: link) { notifications.append((bytes, sequence)) }
        }
        let frames = try g2DeviceAuthFrames(magic: 0x65, mtu: 247, sequence: 0x65)
        let marker = try await bridge.control.command("last_event_seq")
        for frame in frames { try await transport.write(link, characteristic: write, data: frame, withResponse: false) }
        _ = try await bridge.control.command("advance", params: ["ms": .number(1_000)])
        let deadline = Date().addingTimeInterval(120)
        while notifications.count < 2 && Date() < deadline { try await Task.sleep(nanoseconds: 50_000_000) }
        XCTAssertEqual(notifications.count, 2)
        let decoded = try notifications.map { try decodeG2DeviceAuth(frames: [$0.0]) }
        XCTAssertEqual(decoded.map(\.secAuth), [false, true])
        XCTAssertTrue(decoded.allSatisfy { $0.result == 0 })
        XCTAssertEqual(Set(decoded.map(\.magic)).count, 2)
        let events = try await bridge.control.command("events", params: ["since": marker, "limit": .number(100_000)])
        guard case .array(let entries) = events else { throw TransportError.invalidResponse }
        for (bytes, sequence) in notifications {
            let hex = bytes.map { String(format: "%02x", $0) }.joined()
            XCTAssertTrue(entries.contains { entry in
                guard case .object(let event) = entry, event["seq"] == .number(Double(sequence)), event["device"] == .string("g2"), event["kind"] == .string("wire_out"), case .object(let data) = event["data"] else { return false }
                return data["peer"] == .string("g2_r") && data["hex"] == .string(hex)
            })
        }
        let inputs = entries.compactMap { entry -> String? in
            guard case .object(let event) = entry, event["device"] == .string("g2"), event["kind"] == .string("wire_in"), case .object(let data) = event["data"], data["peer"] == .string("g2_r"), case .string(let hex) = data["hex"] else { return nil }
            return hex
        }
        XCTAssertEqual(inputs, frames.map { $0.map { String(format: "%02x", $0) }.joined() })
        XCTAssertTrue(transport.diagnostics.isEmpty)
        await transport.close()
    }

    @MainActor
    func testBridgeProbeAcceptsFirmwareAndRejectsWrongToken() async throws {
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let emulator = try EmulatorFixture(config: ["r1App": .string(root + "/r1/2.5.0.0005/application.bin"), "r1Dat": .string(root + "/r1/2.5.0.0005/application.dat")])
        defer { emulator.close() }
        let bridge = try emulator.startBridge()
        try await BridgeProbe.verify(url: bridge.url.absoluteString, token: bridge.token)
        do { try await BridgeProbe.verify(url: bridge.url.absoluteString, token: "incorrect"); XCTFail("Invalid token accepted") }
        catch TransportError.bridge(let code, let message) { XCTAssertEqual(code, "PROBE_FAILED"); XCTAssertTrue(message.contains("pairing code")) }
        let unauthorized = try EmulatorTransport(url: bridge.url, token: "incorrect")
        do { try await unauthorized.startScan(); XCTFail("Invalid token accepted by transport") } catch {}
        XCTAssertEqual(unauthorized.diagnostics.map(\.kind), ["socket_error"])
        await unauthorized.close()
    }

    @MainActor
    func testFirmwareBridgeRejectsUnsubscribedButtonlessWrite() async throws {
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let emulator = try EmulatorFixture(config: ["r1App": .string(root + "/r1/2.5.0.0005/application.bin"), "r1Dat": .string(root + "/r1/2.5.0.0005/application.dat")])
        defer { emulator.close() }
        let bridge = try emulator.startBridge()
        let transport = try EmulatorTransport(url: bridge.url, token: bridge.token)
        let link = try await transport.connectFirmware(Device(id: "r1", name: "R1", role: .ring))
        do {
            try await transport.write(link, characteristic: "8ec90003-f315-4f60-9fb8-838830daea50", data: Data([1]), withResponse: true)
            XCTFail("Buttonless write without indications was accepted")
        } catch TransportError.bridge(let code, let message) {
            XCTAssertEqual(code, "ATT_ERROR"); XCTAssertTrue(message.contains("0xFD"))
        }
        await transport.close()
    }

    @MainActor
    func testFirmwareBridgeRejectsBootloaderAsNormalRingSession() async throws {
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let emulator = try EmulatorFixture(config: ["g2Bundle": .string(root + "/g2/2.5.0.14/bundle.bin"), "g2DualFirmware": .bool(true), "r1App": .string(root + "/r1/2.5.0.0005/application.bin"), "r1Dat": .string(root + "/r1/2.5.0.0005/application.dat")])
        defer { emulator.close() }
        _ = try emulator.command("send_wire", params: ["device": .string("r1"), "channel": .string("buttonless"), "data": .string("01")])
        let bridge = try emulator.startBridge()
        let transport = try EmulatorTransport(url: bridge.url, token: bridge.token)
        let ring = Device(id: "r1", name: "R1", role: .ring)
        do { _ = try await transport.connect(ring); XCTFail("Bootloader accepted as normal R1") }
        catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "SERVICE_NOT_FOUND") }
        let glasses = try await transport.connect(Device(id: "g2_l", name: "G2", role: .left))
        XCTAssertEqual(glasses.role, .left)
        try await transport.disconnect(glasses)
        let dfu = try await transport.connectFirmware(ring)
        XCTAssertTrue(try transport.hasCharacteristic(dfu, characteristic: "8ec90001-f315-4f60-9fb8-838830daea50"))
        await transport.close()
    }

    func testScopedEmulatorAdvances250MillisecondsAndCloses() throws {
        let root = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let config: [String: JSONValue] = ["seed": .number(7), "r1App": .string(root + "/r1/2.5.0.0005/application.bin"), "r1Dat": .string(root + "/r1/2.5.0.0005/application.dat")]
        var captured: EmulatorFixture?
        let elapsed = try withEmulator(config: config) { emulator -> Double in
            captured = emulator
            guard case .object(let before) = try emulator.command("status"), case .number(let start) = before["time_ms"] else { throw CocoaError(.coderInvalidValue) }
            _ = try emulator.command("advance", params: ["ms": .number(250)])
            guard case .object(let after) = try emulator.command("status"), case .number(let end) = after["time_ms"] else { throw CocoaError(.coderInvalidValue) }
            return end - start
        }
        XCTAssertEqual(elapsed, 250)
        XCTAssertThrowsError(try XCTUnwrap(captured).command("status"))
    }

    func testOriginalFirmwareExposesBundledSchema() throws {
        try withEmulator { emulator in
            guard case .object(let status) = try emulator.command("status") else { return XCTFail("Missing status") }
            XCTAssertEqual(status["backend"], .string("renode"))
            XCTAssertEqual(status["executes_firmware"], .bool(true))
            guard case .array(let names) = try emulator.command("schema_messages") else { return XCTFail("Missing schema") }
            XCTAssertGreaterThanOrEqual(names.count, 16)
            XCTAssertTrue(names.contains(.string("DevCfgDataPackage")))
            guard case .object(let message) = try emulator.command("schema_message", params: ["message": .string("DevCfgDataPackage")]) else { return XCTFail("Missing message") }
            XCTAssertEqual(message["name"], .string("DevCfgDataPackage"))
            guard case .array = message["fields"] else { return XCTFail("Missing fields") }
        }
    }

    func testFirmwareSessionAdvancesTimeAndBridgeControlsSameSession() async throws {
            let emulator = try EmulatorFixture()
            defer { emulator.close() }
            let status = try emulator.command("status")
            guard case .object(let before) = status,
                  case .number(let startingTime) = before["time_ms"] else {
                return XCTFail("Missing firmware time in \(status)")
            }
            _ = try emulator.command("advance", params: ["ms": .number(100)])
            let after = try emulator.command("status")
            guard case .object(let final) = after,
                  case .number(let endingTime) = final["time_ms"] else {
                return XCTFail("Missing firmware time in \(after)")
            }
            XCTAssertEqual(endingTime - startingTime, 100)
            let bridge = try emulator.startBridge()
            do {
                _ = try await EmulatorControl(url: bridge.controlUrl, token: "invalid").command("status")
                XCTFail("The control endpoint accepted an invalid token")
            } catch let error as EmulatorControlError {
                XCTAssertEqual(error.status, 401)
            }
            let remote = try await bridge.control.command("status")
            guard case .object(let state) = remote else { return XCTFail("Expected emulator status") }
            XCTAssertEqual(state["backend"], .string("renode"))
            XCTAssertEqual(state["executes_firmware"], .bool(true))
    }
}
