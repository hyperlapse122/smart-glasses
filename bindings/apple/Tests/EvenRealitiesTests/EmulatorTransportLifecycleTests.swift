import Foundation
import XCTest
@testable import EvenRealities

@MainActor
final class EmulatorTransportLifecycleTests: XCTestCase {
    /// Session-hardening 732 depends on it: a bridge that closed the socket on purpose is not reopened.
    func testSocketThatTheBridgeClosedIsNotRetryable() async throws {
        for (code, expected) in [(URLSessionWebSocketTask.CloseCode.normalClosure, false), (.goingAway, false), (.internalServerError, false), (.abnormalClosure, true)] {
            let socket = FakeBridgeSocket()
            let transport = try makeTransport(socket)
            _ = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
            let received = expectation(description: "disconnect")
            var retryable: Bool?
            transport.onEvent = { event in
                if case .disconnected(_, _, let value) = event { retryable = value; received.fulfill() }
            }
            socket.closeCode = code
            socket.failSocket()
            await fulfillment(of: [received], timeout: 2)
            XCTAssertEqual(retryable, expected, "\(code)")
            await transport.close()
        }
    }

    /// Companion-session 435 and session-hardening 747.
    func testRefusedMtuEndsTheConnectionWithItsOwnError() async throws {
        let socket = FakeBridgeSocket(); socket.refusesMtu = true
        let client = EvenRealitiesClient(transport: try makeTransport(socket))
        client.connect(Device(id: "g2_r", name: "Even G2_S21_R_0201", role: .right))
        let deadline = Date().addingTimeInterval(5)
        while client.snapshot.links.first(where: { $0.role == .g2Right })?.phase != .failed && Date() < deadline { await Task.yield() }
        await client.waitForTransportIdle()
        let link = client.snapshot.links.first { $0.role == .g2Right }
        XCTAssertEqual(link?.phase, .failed)
        XCTAssertEqual(link?.error, "mtu_failed")
        XCTAssertEqual(client.error, "MTU request failed")
        XCTAssertFalse(client.snapshot.reconnectPending)
        XCTAssertEqual(socket.commands.filter { $0 != "wait_clock" }, ["connect", "request_mtu", "disconnect"])

        socket.refusesMtu = false
        client.connect(Device(id: "g2_r", name: "Even G2_S21_R_0201", role: .right))
        let retryDeadline = Date().addingTimeInterval(5)
        while socket.writes.isEmpty && Date() < retryDeadline { await Task.yield() }
        XCTAssertFalse(socket.writes.isEmpty, "The retry never reached the lens")
        let retried = client.snapshot.links.first { $0.role == .g2Right }
        XCTAssertEqual(retried?.mtu, 247)
        XCTAssertNil(retried?.error)
        XCTAssertNil(client.snapshot.error)
        await client.close()
    }

    func testWaitEndsWhenTheDevicesHaveRunThatLongHoweverLongThePhoneWaited() async throws {
        let socket = FakeBridgeSocket(); socket.holdClock = true
        let transport = try makeTransport(socket)
        let phone = ManualPhone(time: 500)
        let clock = DeviceClock(host: phone)
        clock.attach(transport)
        try await socket.nextClockRequest(1)
        XCTAssertEqual(socket.clockRequests, [0])
        try await socket.reach(1_000)
        XCTAssertEqual(clock.now(), 500)
        var done = 0
        _ = clock.schedule(at: clock.now() + 80) { done += 1 }
        phone.advance(60_000)
        try await socket.reach(1_050)
        // The devices stop where the app waits, not a whole step later.
        XCTAssertEqual(socket.clockRequests.last, 1_080)
        XCTAssertEqual(done, 0)
        try await socket.reach(1_080)
        XCTAssertEqual(done, 1)
        XCTAssertNil(clock.fallbackReason)
        clock.close()
        await transport.close()
    }

    func testPhoneTimeCountsAgainOnceTheBridgeIsGone() async throws {
        let socket = FakeBridgeSocket(); socket.holdClock = true
        let transport = try makeTransport(socket)
        let phone = ManualPhone()
        let clock = DeviceClock(host: phone)
        clock.attach(transport)
        try await socket.nextClockRequest(1)
        try await socket.reach(5_000)
        var done = 0
        _ = clock.schedule(at: clock.now() + 5) { done += 1 }
        XCTAssertEqual(phone.waits, [])
        socket.failSocket()
        let deadline = Date().addingTimeInterval(2)
        while phone.waits.isEmpty && Date() < deadline { await Task.yield() }
        phone.advance(4)
        XCTAssertEqual(done, 0)
        phone.advance(1)
        XCTAssertEqual(done, 1)
        clock.close()
        await transport.close()
    }

    func testBridgeWithoutTheClockCommandLeavesTheDevicesOnPhoneTime() async throws {
        let socket = FakeBridgeSocket(); socket.knowsClock = false
        let transport = try makeTransport(socket)
        let phone = ManualPhone()
        let clock = DeviceClock(host: phone)
        var done = 0
        _ = clock.schedule(at: 5) { done += 1 }
        clock.attach(transport)
        let deadline = Date().addingTimeInterval(2)
        while clock.fallbackReason == nil && Date() < deadline { await Task.yield() }
        XCTAssertEqual(clock.fallbackReason, "unsupported")
        phone.advance(5)
        XCTAssertEqual(done, 1)
        XCTAssertEqual(socket.clockRequests, [0])
        XCTAssertTrue(transport.diagnostics.isEmpty)
        // The other commands still work.
        _ = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        clock.close()
        await transport.close()
    }

    func testOnlyUnexpectedSocketLossIsRetryable() async throws {
        for socketLoss in [false, true] {
            let socket = FakeBridgeSocket()
            let transport = try makeTransport(socket)
            let link = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
            let received = expectation(description: "disconnect")
            var retryable: Bool?
            transport.onEvent = { event in
                if case .disconnected(_, _, let value) = event { retryable = value; received.fulfill() }
            }
            if socketLoss { socket.failSocket() }
            else { socket.push(["type": "disconnected", "connectionId": link.id, "peer": "g2_r", "generation": 1, "reason": "peer_disconnected"]) }
            await fulfillment(of: [received], timeout: 2)
            XCTAssertEqual(retryable, socketLoss)
            XCTAssertEqual(transport.diagnostics.map(\.kind), socketLoss ? ["socket_error"] : [])
            await transport.close()
        }
    }

    func testUnsolicitedMalformedMessagesProduceThreeDiagnosticsAndKeepConnection() async throws {
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        XCTAssertTrue(transport.diagnostics.isEmpty)
        socket.pushRaw("{not-json")
        socket.push(["type": "response", "command": "scan_start", "requestId": "scan-x", "result": ["nope": true]])
        socket.pushBinary(Data([0, 1]))
        let delivered = expectation(description: "valid notification after malformed frames")
        transport.onEvent = { event in if case .notification = event { delivered.fulfill() } }
        socket.push(["type": "notification", "connectionId": connection.id, "peer": "g2_r", "generation": 1, "service": "00002760-08c2-11e1-9073-0e8ac72e5450", "timeMs": 1, "characteristic": "00002760-08c2-11e1-9073-0e8ac72e5402", "data": "AQ==", "length": 1, "seq": 1])
        await fulfillment(of: [delivered], timeout: 2)
        XCTAssertEqual(transport.diagnostics.map(\.kind), ["malformed_message", "malformed_message", "malformed_message"])
        XCTAssertEqual(transport.malformedMessageCount, 3)
        XCTAssertFalse(socket.cancelled)
        await transport.close()
    }

    func testMalformedServerErrorsAndAdvertisementUuidFailClosed() async throws {
        for invalid in ["unknownError", "emptyError", "advertisementUUID", "emptyId", "unknownType", "null"] {
            let socket = FakeBridgeSocket(); socket.invalidField = invalid
            let transport = try makeTransport(socket)
            do { try await transport.startScan(); XCTFail("Accepted invalid \(invalid)") }
            catch TransportError.invalidResponse {}
            XCTAssertTrue(socket.cancelled)
            await transport.close()
        }
        let socket = FakeBridgeSocket(); socket.invalidField = "nullError"
        let transport = try makeTransport(socket)
        try await transport.startScan()
        XCTAssertFalse(socket.cancelled)
        await transport.close()
    }

    func testUnknownDisconnectReasonDoesNotEndConnection() async throws {
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let link = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let valid = expectation(description: "valid disconnect")
        var disconnects = 0
        transport.onEvent = { event in if case .disconnected = event { disconnects += 1; valid.fulfill() } }
        let base: [String: Any] = ["type": "disconnected", "connectionId": link.id, "peer": "g2_r", "generation": 1]
        var invalid = base; invalid["reason"] = "vanished"; socket.push(invalid)
        var accepted = base; accepted["reason"] = "requested"; socket.push(accepted)
        await fulfillment(of: [valid], timeout: 2)
        XCTAssertEqual(disconnects, 1)
        await transport.close()
    }

    func testBootloaderRejectsNormalSessionButAcceptsFirmwareProfile() async throws {
        let socket = FakeBridgeSocket(); socket.connectionID = "conn-r1-1"; socket.bootloader = true
        let transport = try makeTransport(socket)
        let ring = Device(id: "r1", name: "R1", role: .ring)
        do { _ = try await transport.connect(ring); XCTFail("Bootloader accepted as an R1 session") }
        catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "SERVICE_NOT_FOUND") }
        let link = try await transport.connectFirmware(ring)
        XCTAssertTrue(try transport.hasCharacteristic(link, characteristic: "8ec90001-f315-4f60-9fb8-838830daea50"))
        await transport.close()
    }

    func testButtonlessAttFailureIsPreservedForCaller() async throws {
        let socket = FakeBridgeSocket(); socket.connectionID = "conn-r1-1"; socket.bootloader = true; socket.attFailure = true
        let transport = try makeTransport(socket)
        let link = try await transport.connectFirmware(Device(id: "r1", name: "R1", role: .ring))
        do {
            try await transport.write(link, characteristic: "8ec90003-f315-4f60-9fb8-838830daea50", data: Data([1]), withResponse: true)
            XCTFail("ATT failure was hidden")
        } catch TransportError.bridge(let code, let message) {
            XCTAssertEqual(code, "ATT_ERROR"); XCTAssertTrue(message.contains("0xFD"))
        }
        await transport.close()
    }

    func testOtaBatchChecksEachFrameAndSendsOneOrderedWrite() async throws {
        let socket = FakeBridgeSocket(); socket.otaService = true; socket.otaBlock = true
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        // Canonical control + block frames for bytes 01 02 03 04 and sequence 2.
        let data = Data([0xaa,0x21,2,3,1,1,0xc0,0,2,0xb2,0xc1, 0xaa,0x21,2,6,1,1,0xc1,0,1,2,3,4,0xc3,0x89])
        var corrupt = data; corrupt[corrupt.count - 1] ^= 1
        do { try await transport.writeOtaBlock(connection, data: corrupt); XCTFail("Invalid CRC accepted") }
        catch TransportError.invalidResponse {}
        XCTAssertTrue(socket.writes.isEmpty)
        let sent = expectation(description: "one OTA block write")
        socket.onWrite = { _ in sent.fulfill() }
        let task = Task { try await transport.writeOtaBlock(connection, data: data) }
        await fulfillment(of: [sent], timeout: 2)
        XCTAssertEqual(socket.writes.count, 1)
        XCTAssertEqual(socket.writes[0].data, data)
        XCTAssertTrue(socket.writes[0].otaBlock)
        XCTAssertFalse(socket.writes[0].withResponse)
        socket.finishWrite(at: 0)
        try await task.value
        await transport.close()

        let narrowSocket = FakeBridgeSocket(); narrowSocket.otaService = true; narrowSocket.otaBlock = true; narrowSocket.negotiatedMTU = 23
        let narrow = try makeTransport(narrowSocket)
        let link = try await narrow.connect(Device(id: "g2_r", name: "G2", role: .right))
        // A correct 24-byte frame does not fit an ATT MTU of 23.
        let large = Data([0xaa,0x21,2,3,1,1,0xc0,0,2,0xb2,0xc1, 0xaa,0x21,2,16,1,1,0xc1,0] + Array(repeating: UInt8(0), count: 14) + [0x6a, 0xa9])
        XCTAssertTrue(validateG2OtaBlock(data: large, mtu: 247))
        do { try await narrow.writeOtaBlock(link, data: large); XCTFail("Oversized frame accepted") }
        catch TransportError.invalidResponse {}
        XCTAssertTrue(narrowSocket.writes.isEmpty)
        await narrow.close()
    }

    func testMalformedConnectAndMtuResponsesFailClosed() async throws {
        for invalid in ["generation", "mtu", "previousMtu"] {
            let socket = FakeBridgeSocket(); socket.invalidField = invalid
            let transport = try makeTransport(socket)
            do { _ = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right)); XCTFail("Accepted invalid \(invalid)") }
            catch TransportError.invalidResponse {}
            XCTAssertTrue(socket.cancelled)
            await transport.close()
        }
    }

    func testConnectRejectsValidResponseForDifferentRequestedPeer() async throws {
        let socket = FakeBridgeSocket()
        socket.connectionID = "conn-r1-1"; socket.bootloader = true
        let transport = try makeTransport(socket)
        do {
            _ = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
            XCTFail("Accepted a valid R1 response to a G2 request")
        } catch TransportError.invalidResponse {}
        XCTAssertTrue(socket.cancelled)
        await transport.close()
    }

    func testRequestMtuValidatesRangeAndUpdatesActiveConnection() async throws {
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let initial = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        for mtu in [22, 518] {
            do { _ = try await transport.requestMtu(initial, mtu: mtu); XCTFail("Invalid MTU accepted") }
            catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "INVALID_MTU") }
        }
        socket.negotiatedMTU = 23
        let narrow = try await transport.requestMtu(initial, mtu: 23)
        XCTAssertEqual(narrow.mtu, 23)
        do { try await transport.write(narrow, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data(repeating: 0, count: 21), withResponse: false); XCTFail("Oversized ATT write accepted") }
        catch TransportError.payloadTooLarge {}
        await transport.close()
    }

    func testRawReadRejectsUnknownAndWrongPeerBeforeSending() async throws {
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        for characteristic in ["2a00", "00000000-0000-0000-0000-000000000000", "bae80013-4f05-4503-8e65-3af1f7329d1f"] {
            do { _ = try await transport.read(connection, characteristic: characteristic); XCTFail("Unknown characteristic accepted") }
            catch SdkError.InvalidInput(let detail) { XCTAssertEqual(detail, "unknown_characteristic") }
        }
        XCTAssertEqual(socket.readCount, 0)
        let name = try await transport.read(connection, characteristic: "00002A00-0000-1000-8000-00805F9B34FB")
        XCTAssertEqual(name, Data("G2".utf8))
        XCTAssertEqual(socket.readCount, 1)
        await transport.close()
    }

    func testFirmwareCapabilitiesRequireOtaServiceAndReportLeftMicrophone() async throws {
        for hasService in [false, true] {
            let socket = FakeBridgeSocket()
            socket.otaService = hasService; socket.otaBlock = true; socket.leftMic = true
            let transport = try makeTransport(socket)
            let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
            let capabilities = try transport.otaCapability(connection)
            XCTAssertEqual(capabilities.supported, hasService)
            XCTAssertEqual(capabilities.batch, hasService)
            XCTAssertTrue(transport.g2LeftMicrophone)
            await transport.close()
        }
    }

    func testBridgeCapabilitiesRetainG2OtaWhenRingConnects() async throws {
        let socket = FakeBridgeSocket(); socket.otaService = true; socket.leftMic = true
        let transport = try makeTransport(socket)
        XCTAssertEqual(transport.capabilities.backend, "renode")
        XCTAssertTrue(transport.capabilities.executesFirmware)
        XCTAssertFalse(transport.capabilities.bondControl)
        XCTAssertFalse(transport.capabilities.modeledRingBinding)
        XCTAssertTrue(transport.capabilities.macAddress)
        XCTAssertTrue(transport.capabilities.r1Dfu)
        XCTAssertFalse(transport.capabilities.g2LeftMic)
        XCTAssertFalse(transport.capabilities.g2Ota)
        _ = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        XCTAssertTrue(transport.capabilities.g2Ota)
        XCTAssertTrue(transport.capabilities.g2LeftMic)
        socket.connectionID = "conn-r1-1"; socket.bootloader = true; socket.currentMTU = 23
        _ = try await transport.connectFirmware(Device(id: "r1", name: "R1", role: .ring))
        XCTAssertTrue(transport.capabilities.g2Ota)
        await transport.close()
    }

    func testReplacedConnectionHasDistinctErrorAndCloseDisposesTransport() async throws {
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let disconnected = expectation(description: "replacement observed")
        transport.onEvent = { if case .disconnected = $0 { disconnected.fulfill() } }
        socket.push(["type": "disconnected", "connectionId": connection.id, "peer": "g2_r", "generation": 1, "reason": "replaced"])
        await fulfillment(of: [disconnected], timeout: 2)
        do {
            try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([1]), withResponse: false)
            XCTFail("Replaced connection accepted a write")
        } catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "stale_connection") }
        await transport.close()
        do {
            _ = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
            XCTFail("Disposed transport reconnected")
        } catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "transport_disposed") }
    }

    func testSessionSnapshotDoesNotExposeBridgeToken() async throws {
        let socket = FakeBridgeSocket()
        let token = "secret-example-token-unique"
        let transport = try EmulatorTransport(url: URL(string: "ws://localhost:1234")!, token: token, timeoutNanoseconds: 1_000_000_000) { _ in socket }
        let client = EvenRealitiesClient(transport: transport)
        XCTAssertFalse(String(reflecting: client.snapshot).contains(token))
        client.startScan()
        let deadline = Date().addingTimeInterval(2)
        while client.snapshot.scanning == false && Date() < deadline { try await Task.sleep(nanoseconds: 10_000_000) }
        XCTAssertFalse(String(reflecting: client.snapshot).contains(token))
        XCTAssertFalse(transport.diagnostics.contains { $0.message.contains(token) || $0.kind.contains(token) })
        await client.close()
    }

    func testModeledBindingRequiresVerifiedExplicitCapability() async throws {
        for value in [nil, false, true, "invalid"] as [Any?] {
            let socket = FakeBridgeSocket(); socket.modeledRingBinding = value
            let transport = try makeTransport(socket)
            XCTAssertFalse(transport.verifiedFirmwareMetadata)
            XCTAssertFalse(transport.capabilities.modeledRingBinding)
            _ = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
            XCTAssertTrue(transport.verifiedFirmwareMetadata)
            XCTAssertEqual(transport.capabilities.modeledRingBinding, value as? Bool == true)
            await transport.close()
        }
    }

    func testOtaCapabilityRequiresAllFourCharacteristics() async throws {
        for suffix in ["0001", "0002", "5401", "5402"] {
            let socket = FakeBridgeSocket(); socket.otaService = true; socket.otaBlock = true
            socket.missingOtaCharacteristic = "00002760-08c2-11e1-9073-0e8ac72e" + suffix
            let transport = try makeTransport(socket)
            let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
            let capability = try transport.otaCapability(connection)
            XCTAssertFalse(capability.supported, "Missing \(suffix) should disable OTA")
            XCTAssertFalse(capability.batch)
            await transport.close()
        }
    }

    func testOtaCapabilityRejectsCharacteristicsUnderWrongService() async throws {
        let socket = FakeBridgeSocket(); socket.otaService = true; socket.otaBlock = true
        socket.wrongOtaControlService = true
        let transport = try makeTransport(socket)
        do {
            let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
            let capability = try transport.otaCapability(connection)
            XCTAssertFalse(capability.supported)
            XCTAssertFalse(capability.batch)
        } catch TransportError.invalidResponse {
            // The shared bridge validator can reject this inconsistent profile earlier.
        }
        await transport.close()
    }

    func testWaitClockRejectsMalformedAndUnsafeTimeValues() async throws {
        for value in [true, -1, 1.5, "10", 9_007_199_254_740_992] as [Any] {
            let socket = FakeBridgeSocket()
            socket.clockValue = value
            let transport = try makeTransport(socket)
            do {
                _ = try await transport.waitForDeviceTime(untilMs: 1)
                XCTFail("Malformed clock value accepted: \(value)")
            } catch TransportError.invalidResponse {
                XCTAssertTrue(socket.cancelled)
            }
            await transport.close()
        }
        for value in [Int64(0), 250, 9_007_199_254_740_991] {
            let socket = FakeBridgeSocket()
            socket.clockValue = value
            let transport = try makeTransport(socket)
            let actual = try await transport.waitForDeviceTime(untilMs: 1)
            XCTAssertEqual(actual, value)
            await transport.close()
        }
    }

    func testWritesAreSerializedAndRespectNegotiatedMTU() async throws {
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        XCTAssertTrue(try transport.hasCharacteristic(connection, characteristic: "00002760-08C2-11E1-9073-0E8AC72E5401"))
        XCTAssertFalse(try transport.hasCharacteristic(connection, characteristic: "missing"))
        let firstSent = expectation(description: "first write")
        let secondSent = expectation(description: "second write")
        let thirdSent = expectation(description: "third write")
        socket.onWrite = { count in
            if count == 1 { firstSent.fulfill() }
            if count == 2 { secondSent.fulfill() }
            if count == 3 { thirdSent.fulfill() }
        }
        let first = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([1]), withResponse: false) }
        await fulfillment(of: [firstSent], timeout: 2)
        let second = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([2]), withResponse: false) }
        let third = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([3]), withResponse: false) }
        await Task.yield()
        XCTAssertEqual(socket.writes.count, 1)
        socket.finishWrite(at: 0)
        await fulfillment(of: [secondSent], timeout: 2)
        XCTAssertEqual(socket.writes.count, 2)
        socket.finishWrite(at: 1)
        await fulfillment(of: [thirdSent], timeout: 2)
        socket.finishWrite(at: 2)
        try await first.value
        try await second.value
        try await third.value
        XCTAssertEqual(socket.writes.map(\.data), [Data([1]), Data([2]), Data([3])])
        XCTAssertTrue(transport.diagnostics.isEmpty)
        do {
            try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data(repeating: 0, count: 245), withResponse: false)
            XCTFail("A frame larger than MTU minus three was accepted")
        } catch TransportError.payloadTooLarge {}
        await transport.close()
    }

    func testCancelledInFlightWriteClosesSocketAndRejectsMoreWork() async throws {
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let sent = expectation(description: "write sent")
        socket.onWrite = { _ in sent.fulfill() }
        let task = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([1]), withResponse: false) }
        await fulfillment(of: [sent], timeout: 2)
        task.cancel()
        do { try await task.value; XCTFail("Cancelled write succeeded") } catch {}
        XCTAssertTrue(socket.cancelled)
        do {
            try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([2]), withResponse: false)
            XCTFail("Write accepted after cancellation")
        } catch TransportError.connectionClosed {}
        XCTAssertEqual(socket.writes.count, 1)
        await transport.close()
    }

    func testTimeoutClosesConnectionAndStaleEventsAreIgnored() async throws {
        let socket = FakeBridgeSocket()
        let replacement = FakeBridgeSocket()
        replacement.connectionID = "conn-g2_r-2"
        var socketsCreated = 0
        let transport = try EmulatorTransport(url: URL(string: "ws://localhost:1234")!, token: "private", timeoutNanoseconds: 100_000_000) { _ in
            socketsCreated += 1
            return socketsCreated == 1 ? socket : replacement
        }
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let delivered = expectation(description: "current notification")
        var seen: [String] = []
        transport.onEvent = { event in
            if case .notification(let id, _, _, _) = event { seen.append(id); delivered.fulfill() }
        }
        socket.push(["type": "notification", "connectionId": "conn-g2_r-9", "peer": "g2_r", "generation": 9, "service": "00002760-08c2-11e1-9073-0e8ac72e5450", "timeMs": 1, "characteristic": "00002760-08c2-11e1-9073-0e8ac72e5402", "data": "AQ==", "length": 1, "seq": 1])
        socket.push(["type": "disconnected", "connectionId": "conn-g2_r-9", "peer": "g2_r", "generation": 9, "reason": "peer_disconnected"])
        socket.push(["type": "notification", "connectionId": connection.id, "peer": "g2_r", "generation": 1, "service": "00002760-08c2-11e1-9073-0e8ac72e5450", "timeMs": 1, "characteristic": "00002760-08c2-11e1-9073-0e8ac72e5402", "data": "Ag==", "length": 1, "seq": 2])
        await fulfillment(of: [delivered], timeout: 2)
        XCTAssertEqual(seen, [connection.id])
        let firstSent = expectation(description: "first write sent")
        socket.onWrite = { _ in firstSent.fulfill() }
        let first = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([3]), withResponse: false) }
        await fulfillment(of: [firstSent], timeout: 2)
        let queued = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([4]), withResponse: false) }
        do { try await first.value; XCTFail("Unanswered write should time out") }
        catch let TransportError.bridge(code, _) { XCTAssertEqual(code, "TIMEOUT") }
        do { try await queued.value; XCTFail("Queued write survived timeout") } catch {}
        XCTAssertEqual(socket.writes.count, 1)
        XCTAssertTrue(socket.cancelled)
        do { try await transport.subscribe(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", enabled: true); XCTFail("Stale connection accepted") }
        catch TransportError.connectionClosed {}
        let reopened = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        XCTAssertEqual(reopened.id, "conn-g2_r-2")
        XCTAssertEqual(socketsCreated, 2)
        do { try await transport.subscribe(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", enabled: true); XCTFail("Old connection revived") }
        catch TransportError.connectionClosed {}
        await transport.close()
    }

    func testCloseRejectsPendingWriteAndNewOperations() async throws {
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let sent = expectation(description: "write sent")
        socket.onWrite = { _ in sent.fulfill() }
        let task = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([1]), withResponse: false) }
        await fulfillment(of: [sent], timeout: 2)
        await transport.close()
        do { try await task.value; XCTFail("Pending write survived close") } catch {}
        do { try await transport.startScan(); XCTFail("Closed transport restarted") } catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "transport_disposed") }
        XCTAssertTrue(socket.cancelled)
    }

    func testWrongTokenDoesNotFabricateConnectionOrRetryAutomatically() async throws {
        let socket = FakeBridgeSocket()
        socket.sendError = TransportError.bridge(code: "UNAUTHORIZED", message: "Authentication failed")
        var created = 0
        let transport = try EmulatorTransport(url: URL(string: "ws://localhost:1234")!, token: "wrong", timeoutNanoseconds: 2_000_000_000) { _ in created += 1; return socket }
        do {
            _ = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
            XCTFail("Unauthorized connection succeeded")
        } catch let TransportError.bridge(code, _) { XCTAssertEqual(code, "UNAUTHORIZED") }
        XCTAssertTrue(socket.cancelled)
        XCTAssertEqual(created, 1)
        XCTAssertEqual(transport.diagnostics.map(\.kind), ["socket_error"])
        await transport.close()
    }

    func testRejectsNonFirmwareBackendAndClosesSocket() async throws {
        let socket = FakeBridgeSocket()
        socket.backend = "mock"
        let transport = try makeTransport(socket)
        do {
            _ = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
            XCTFail("Non-firmware backend was accepted")
        } catch TransportError.invalidResponse {}
        XCTAssertTrue(socket.cancelled)
        await transport.close()
    }

    func testAcknowledgedWriteSurvivesFollowingDisconnect() async throws {
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let sent = expectation(description: "write sent")
        let disconnected = expectation(description: "disconnect delivered")
        socket.onWrite = { _ in sent.fulfill() }
        transport.onEvent = { event in if case .disconnected = event { disconnected.fulfill() } }
        let write = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([1]), withResponse: false) }
        await fulfillment(of: [sent], timeout: 2)
        socket.finishWrite(at: 0)
        socket.push(["type": "disconnected", "connectionId": connection.id, "peer": "g2_r", "generation": 1, "reason": "peer_disconnected"])
        try await write.value
        await fulfillment(of: [disconnected], timeout: 2)
        await transport.close()
    }

    func testDisconnectFailsUnacknowledgedAndQueuedWrites() async throws {
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let sent = expectation(description: "write sent")
        socket.onWrite = { _ in sent.fulfill() }
        let first = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([1]), withResponse: false) }
        await fulfillment(of: [sent], timeout: 2)
        let second = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([2]), withResponse: false) }
        socket.push(["type": "disconnected", "connectionId": connection.id, "peer": "g2_r", "generation": 1, "reason": "peer_disconnected"])
        do { try await first.value; XCTFail("Disconnected write succeeded") } catch TransportError.connectionClosed {}
        do { try await second.value; XCTFail("Queued write succeeded") } catch TransportError.connectionClosed {}
        XCTAssertEqual(socket.writes.count, 1)
        socket.finishWrite(at: 0) // A late acknowledgement must not resurrect the connection.
        await transport.close()
    }

    func testMalformedNotificationsAndReplaysAreIgnored() async throws {
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let delivered = expectation(description: "only the valid notifications")
        delivered.expectedFulfillmentCount = 2
        var values: [Data] = []
        var sequences: [UInt64] = []
        transport.onEvent = { event in
            if case .notification(_, _, let data, _) = event {
                values.append(data)
                if let sequence = transport.lastNotificationSequence(for: connection) { sequences.append(sequence) }
                delivered.fulfill()
            }
        }
        let base: [String: Any] = ["type": "notification", "connectionId": connection.id, "peer": "g2_r", "generation": 1,
                                  "service": "00002760-08c2-11e1-9073-0e8ac72e5450", "timeMs": 1, "characteristic": "00002760-08c2-11e1-9073-0e8ac72e5402", "data": "AQ==", "length": 1, "seq": 1]
        socket.push(base)
        for (key, value) in [("peer", "r1" as Any), ("generation", 2), ("generation", true), ("seq", true), ("timeMs", -1), ("service", "bae80001-4f05-4503-8e65-3af1f7329d1f"), ("data", "***"), ("length", 2), ("length", true),
                             ("characteristic", "bad"), ("characteristic", "00002760-08c2-11e1-9073-0e8ac72e5401")] {
            var invalid = base; invalid["seq"] = 2; invalid[key] = value; socket.push(invalid)
        }
        socket.push(base) // Repeated sequence is rejected.
        var valid = base; valid["seq"] = 2; valid["data"] = "Ag=="; socket.push(valid)
        await fulfillment(of: [delivered], timeout: 2)
        XCTAssertEqual(values, [Data([1]), Data([2])])
        XCTAssertEqual(sequences, [1, 2])
        XCTAssertGreaterThan(transport.malformedMessageCount, 0)
        await transport.close()
    }

    func testMismatchedResponseCommandFailsClosed() async throws {
        let socket = FakeBridgeSocket()
        socket.responseCommandOverride = "write"
        let transport = try makeTransport(socket)
        do {
            _ = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
            XCTFail("A response to a different command was accepted")
        } catch TransportError.invalidResponse {}
        XCTAssertTrue(socket.cancelled)
        await transport.close()
    }

    func testMalformedScanAdvertisementFailsClosed() async throws {
        let socket = FakeBridgeSocket(); socket.badAdvertisement = true
        let transport = try makeTransport(socket)
        do { try await transport.startScan(); XCTFail("Invalid advertisement accepted") }
        catch TransportError.invalidResponse {}
        XCTAssertTrue(socket.cancelled)
    }

    func testMismatchedWriteResultFailsClosed() async throws {
        let socket = FakeBridgeSocket(); socket.corruptWriteResult = true
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let sent = expectation(description: "write sent")
        socket.onWrite = { _ in sent.fulfill() }
        let task = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([1]), withResponse: false) }
        await fulfillment(of: [sent], timeout: 2)
        socket.finishWrite(at: 0)
        do { try await task.value; XCTFail("Incorrect written byte count accepted") }
        catch TransportError.invalidResponse {}
        XCTAssertTrue(socket.cancelled)
    }

    func testInvalidConnectionIdsAndCharacteristicsAreRejected() async throws {
        for invalid in ["conn-g2_r-0", "conn-g2_r-01", "conn-g2-r-1", "conn-r1-1/../x", "conn-unknown-1"] {
            let socket = FakeBridgeSocket(); socket.connectionID = invalid
            let transport = try makeTransport(socket)
            do {
                _ = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
                XCTFail("Invalid connection ID accepted: \(invalid)")
            } catch TransportError.invalidResponse {}
            await transport.close()
        }
        let socket = FakeBridgeSocket()
        let transport = try makeTransport(socket)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        do { try await transport.subscribe(connection, characteristic: "bad", enabled: true); XCTFail("Invalid UUID accepted") }
        catch TransportError.invalidResponse {}
        XCTAssertEqual(socket.writes.count, 0)
        await transport.close()
    }

    func testFirmwareExecuteHasExtendedWriteTimeout() async throws {
        let socket = FakeBridgeSocket(); socket.connectionID = "conn-r1-1"; socket.bootloader = true
        let transport = try makeTransport(socket, timeout: 50_000_000)
        let connection = try await transport.connectFirmware(Device(id: "r1", name: "R1", role: .ring))
        let sent = expectation(description: "execute write sent")
        socket.onWrite = { _ in sent.fulfill() }
        let write = Task { try await transport.write(connection, characteristic: "8ec90001-f315-4f60-9fb8-838830daea50", data: Data([4]), withResponse: true) }
        await fulfillment(of: [sent], timeout: 2)
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertFalse(socket.cancelled)
        socket.finishWrite(at: 0)
        try await write.value
        await transport.close()
    }

    func testFirmwareClockAndOtaBatchOutlastOrdinaryRequestTimeout() async throws {
        let socket = FakeBridgeSocket(); socket.holdClock = true; socket.otaService = true; socket.otaBlock = true
        let transport = try makeTransport(socket, timeout: 50_000_000)
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let sent = expectation(description: "clock request sent")
        socket.onClock = { sent.fulfill() }
        let clock = Task { try await transport.waitForDeviceTime(untilMs: 1) }
        await fulfillment(of: [sent], timeout: 2)
        try await Task.sleep(nanoseconds: 150_000_000)
        XCTAssertFalse(socket.cancelled)
        socket.finishClock()
        let actualTime = try await clock.value
        XCTAssertEqual(actualTime, 0)
        let writeSent = expectation(description: "OTA block sent")
        socket.onWrite = { _ in writeSent.fulfill() }
        let batch = Data([0xaa,0x21,2,3,1,1,0xc0,0,2,0xb2,0xc1, 0xaa,0x21,2,6,1,1,0xc1,0,1,2,3,4,0xc3,0x89])
        let write = Task { try await transport.writeOtaBlock(connection, data: batch) }
        await fulfillment(of: [writeSent], timeout: 2)
        try await Task.sleep(nanoseconds: 150_000_000)
        XCTAssertFalse(socket.cancelled)
        socket.finishWrite(at: 0)
        try await write.value
        let endSent = expectation(description: "OTA end sent")
        socket.onWrite = { _ in endSent.fulfill() }
        let endFrame = Data([0xaa, 0x21, 1, 3, 1, 1, 0xc0, 0, 3, 0, 0])
        let end = Task { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e0001", data: endFrame, withResponse: false) }
        await fulfillment(of: [endSent], timeout: 2)
        try await Task.sleep(nanoseconds: 150_000_000)
        XCTAssertFalse(socket.cancelled)
        socket.finishWrite(at: 1)
        try await end.value
        await transport.close()
    }

    func testUnresponsiveFirmwareClockClosesSharedSocketAtBound() async throws {
        let socket = FakeBridgeSocket(); socket.holdClock = true
        let transport = try EmulatorTransport(url: URL(string: "ws://localhost:1234")!, token: "private", timeoutNanoseconds: 25_000_000, firmwareTimeoutNanoseconds: 100_000_000, firmwareEndTimeoutNanoseconds: 150_000_000) { _ in socket }
        let connection = try await transport.connect(Device(id: "g2_r", name: "G2", role: .right))
        let sent = expectation(description: "clock request sent")
        socket.onClock = { sent.fulfill() }
        let clock = Task { try await transport.waitForDeviceTime(untilMs: 1) }
        await fulfillment(of: [sent], timeout: 2)
        do { _ = try await clock.value; XCTFail("Unresponsive clock succeeded") }
        catch TransportError.bridge(let code, _) { XCTAssertEqual(code, "TIMEOUT") }
        XCTAssertTrue(socket.cancelled)
        XCTAssertEqual(transport.timedOutCommand, "wait_clock")
        socket.finishClock() // Late response cannot resurrect the connection.
        do { try await transport.write(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5401", data: Data([1]), withResponse: false); XCTFail("Closed connection accepted write") }
        catch TransportError.connectionClosed {}
        await transport.close()
    }

    func testFirmwareBridgeConnectCanOutlastOrdinaryRequestTimeout() async throws {
        let socket = FakeBridgeSocket(); socket.holdConnect = true
        let transport = try makeTransport(socket, timeout: 50_000_000)
        let sent = expectation(description: "connect request sent")
        socket.onConnect = { sent.fulfill() }
        let connection = Task { try await transport.connect(Device(id: "g2_r", name: "G2", role: .right)) }
        await fulfillment(of: [sent], timeout: 2)
        try await Task.sleep(nanoseconds: 150_000_000)
        XCTAssertFalse(socket.cancelled)
        socket.finishConnect()
        let result = try await connection.value
        XCTAssertEqual(result.id, "conn-g2_r-1")
        await transport.close()
    }

    private func makeTransport(_ socket: FakeBridgeSocket, timeout: UInt64 = 2_000_000_000) throws -> EmulatorTransport {
        try EmulatorTransport(url: URL(string: "ws://localhost:1234")!, token: "private", timeoutNanoseconds: timeout) { _ in socket }
    }
}

@MainActor
private final class FakeBridgeSocket: BridgeSocket {
    struct Write { let id: String; let data: Data; let connectionID: String; let characteristic: String; let withResponse: Bool; let otaBlock: Bool }
    var writes: [Write] = []
    var sendError: Error?
    var backend = "renode"
    var connectionID = "conn-g2_r-1"
    var responseCommandOverride: String?
    var holdConnect = false
    var holdClock = false
    var knowsClock = true
    var refusesMtu = false
    private(set) var commands: [String] = []
    private(set) var clockRequests: [Int64] = []
    var onClock: (() -> Void)?
    private var heldClockID: String?
    var badAdvertisement = false
    var corruptWriteResult = false
    var clockValue: Any = 0
    var otaService = false
    var modeledRingBinding: Any?
    var missingOtaCharacteristic: String?
    var wrongOtaControlService = false
    var otaBlock = false
    var leftMic = false
    var invalidField = ""
    var negotiatedMTU = 247
    var currentMTU = 23
    var bootloader = false
    var attFailure = false
    var readCount = 0
    var onConnect: (() -> Void)?
    private var heldConnectID: String?
    var onWrite: ((Int) -> Void)?
    private var requests: [String: String] = [:]
    private var incoming: [URLSessionWebSocketTask.Message] = []
    private var receiver: CheckedContinuation<URLSessionWebSocketTask.Message, Error>?
    private(set) var cancelled = false
    var closeCode = URLSessionWebSocketTask.CloseCode.invalid

    func resume() {}
    func send(_ message: URLSessionWebSocketTask.Message) async throws {
        if let sendError { throw sendError }
        guard case .string(let text) = message,
              let object = try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any],
              let type = object["type"] as? String, let id = object["requestId"] as? String else { throw TransportError.invalidResponse }
        requests[id] = type
        commands.append(type)
        switch type {
        case "connect":
            if holdConnect { heldConnectID = id; onConnect?() } else { respondConnect(id) }
        case "request_mtu":
            if refusesMtu { push(["type": "error", "requestId": id, "code": "EMULATOR_ERROR", "message": "The lens kept its MTU"]); break }
            respond(id, result: ["connectionId": connectionID, "mtu": negotiatedMTU, "previousMtu": invalidField == "previousMtu" ? 22 : currentMTU])
            currentMTU = negotiatedMTU
        case "disconnect": respond(id, result: ["connectionId": connectionID, "disconnected": true])
        case "subscribe": respond(id, result: ["connectionId": connectionID, "characteristic": object["characteristic"]!, "subscribed": object["enable"]!])
        case "read":
            readCount += 1
            respond(id, result: ["connectionId": connectionID, "characteristic": object["characteristic"]!, "data": Data("G2".utf8).base64EncodedString()])
        case "scan_start":
            if invalidField == "null" { pushRaw("null") }
            else if invalidField == "unknownType" { push(["type": "unknown"]) }
            else if invalidField == "emptyId" { push(["type": "response", "command": "scan_start", "requestId": "", "result": ["scanning": true, "advertisements": []]]) }
            else if invalidField == "unknownError" || invalidField == "emptyError" {
                push(["type": "error", "requestId": id, "code": invalidField == "unknownError" ? "NOT_A_CODE" : "INTERNAL_ERROR", "message": invalidField == "emptyError" ? "" : "error"])
            } else {
                if invalidField == "nullError" { push(["type": "error", "requestId": NSNull(), "code": "INVALID_JSON", "message": "bad json"]) }
                let invalidAd: [String: Any] = ["peer": "g2_r", "name": "G2", "address": badAdvertisement ? "not-a-mac" : "02:45:76:00:02:01", "connectable": true, "serviceUuids": invalidField == "advertisementUUID" ? ["unknown"] : [], "emulator": ["backend": "renode", "executesFirmware": true]]
                respond(id, result: ["scanning": true, "advertisements": badAdvertisement || invalidField == "advertisementUUID" ? [invalidAd] : []])
            }
        case "scan_stop": respond(id, result: ["scanning": false])
        case "wait_clock":
            clockRequests.append((object["untilMs"] as? NSNumber)?.int64Value ?? -1)
            if !knowsClock { push(["type": "error", "requestId": id, "code": "UNKNOWN_COMMAND", "message": "unknown command wait_clock"]); break }
            if holdClock { heldClockID = id; onClock?() } else { respond(id, result: ["timeMs": clockValue]) }
        case "write":
            guard let encoded = object["data"] as? String, let data = Data(base64Encoded: encoded) else { throw TransportError.invalidResponse }
            if attFailure { push(["type": "error", "requestId": id, "code": "ATT_ERROR", "message": "ATT 0xFD: indications required"]); break }
            writes.append(Write(id: id, data: data, connectionID: object["connectionId"] as! String, characteristic: object["characteristic"] as! String, withResponse: object["withResponse"] as! Bool, otaBlock: object["otaBlock"] as? Bool ?? false)); onWrite?(writes.count)
        default: respond(id, result: [:])
        }
    }

    func receive() async throws -> URLSessionWebSocketTask.Message {
        if !incoming.isEmpty { return incoming.removeFirst() }
        if cancelled { throw TransportError.connectionClosed }
        return try await withCheckedThrowingContinuation { receiver = $0 }
    }

    func cancel(with closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?) {
        cancelled = true
        receiver?.resume(throwing: TransportError.connectionClosed)
        receiver = nil
    }

    func finishWrite(at index: Int) { let w = writes[index]; respond(w.id, result: ["connectionId": w.connectionID, "characteristic": w.characteristic, "written": w.data.count + (corruptWriteResult ? 1 : 0), "withResponse": w.withResponse]) }
    /// Answers the open wait with `timeMs` and returns once the next one arrived.
    func reach(_ timeMs: Int64) async throws {
        let count = clockRequests.count
        clockValue = timeMs
        finishClock()
        try await nextClockRequest(count + 1)
    }
    func nextClockRequest(_ count: Int) async throws {
        let deadline = Date().addingTimeInterval(5)
        while clockRequests.count < count {
            guard Date() < deadline else { throw TransportError.bridge(code: "TIMEOUT", message: "No clock request \(count)") }
            await Task.yield()
        }
    }
    func finishConnect() { if let id = heldConnectID { heldConnectID = nil; respondConnect(id) } }
    func finishClock() { if let id = heldClockID { heldClockID = nil; respond(id, result: ["timeMs": clockValue]) } }
    private func respondConnect(_ id: String) {
        var services: [[String: Any]] = [["uuid": "00002760-08c2-11e1-9073-0e8ac72e5450", "characteristics": [["uuid": "00002760-08c2-11e1-9073-0e8ac72e5401", "properties": ["writeWithoutResponse"]], ["uuid": "00002760-08c2-11e1-9073-0e8ac72e5402", "properties": ["notify"]]]]]
        if otaService { services.append(["uuid": "00002760-08c2-11e1-9073-0e8ac72e1001", "characteristics": [["uuid": "00002760-08c2-11e1-9073-0e8ac72e0001", "properties": ["writeWithoutResponse"]], ["uuid": "00002760-08c2-11e1-9073-0e8ac72e0002", "properties": ["notify"]]]]) }
        if wrongOtaControlService && services.count > 1 {
            let first = services[0]["characteristics"]!
            services[0]["characteristics"] = services[1]["characteristics"]
            services[1]["characteristics"] = first
        }
        if bootloader { services = [["uuid": "0000fe59-0000-1000-8000-00805f9b34fb", "characteristics": [["uuid": "8ec90001-f315-4f60-9fb8-838830daea50", "properties": ["write", "notify"]], ["uuid": "8ec90002-f315-4f60-9fb8-838830daea50", "properties": ["writeWithoutResponse"]]]]] }
        if let missing = missingOtaCharacteristic {
            for index in services.indices {
                if let entries = services[index]["characteristics"] as? [[String: Any]] {
                    services[index]["characteristics"] = entries.filter { $0["uuid"] as? String != missing }
                }
            }
        }
        let peer = connectionID.hasPrefix("conn-r1-") ? "r1" : "g2_r"
        var metadata: [String: Any] = ["backend": backend, "executesFirmware": true, "g2LeftMic": leftMic]
        if let modeledRingBinding { metadata["modeledRingBinding"] = modeledRingBinding }
        respond(id, result: ["connectionId": connectionID, "peer": peer, "generation": invalidField == "generation" ? 2 : (connectionID.hasSuffix("-2") ? 2 : 1), "mtu": invalidField == "mtu" ? 22 : 23, "name": "G2", "address": "02:45:76:00:02:01", "services": services, "otaBlock": otaBlock, "emulator": metadata])
    }
    func respond(_ id: String, result: [String: Any]) { push(["type": "response", "command": responseCommandOverride ?? requests[id] ?? "", "requestId": id, "result": result]) }
    func push(_ message: [String: Any]) {
        let data = try! JSONSerialization.data(withJSONObject: message)
        let value = URLSessionWebSocketTask.Message.string(String(decoding: data, as: UTF8.self))
        if let receiver { self.receiver = nil; receiver.resume(returning: value) } else { incoming.append(value) }
    }
    func pushBinary(_ data: Data) {
        let value = URLSessionWebSocketTask.Message.data(data)
        if let receiver { self.receiver = nil; receiver.resume(returning: value) } else { incoming.append(value) }
    }
    func pushRaw(_ value: String) {
        let message = URLSessionWebSocketTask.Message.string(value)
        if let receiver { self.receiver = nil; receiver.resume(returning: message) } else { incoming.append(message) }
    }
    func failSocket() { receiver?.resume(throwing: URLError(.networkConnectionLost)); receiver = nil }
}
