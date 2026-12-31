#if canImport(CoreBluetooth)
import CoreBluetooth
import XCTest
@testable import EvenRealities

final class BluetoothEntryPointTests: XCTestCase {
    private let control = "00002760-08c2-11e1-9073-0e8ac72e5450"
    private let writer = "00002760-08c2-11e1-9073-0e8ac72e5401"
    private let notify = "00002760-08c2-11e1-9073-0e8ac72e5402"
    private let rawService = "00002760-08c2-11e1-9073-0e8ac72e6450"
    private let rawNotify = "00002760-08c2-11e1-9073-0e8ac72e6402"
    private let ringService = "bae80001-4f05-4503-8e65-3af1f7329d1f"
    private let ringWriter = "bae80012-4f05-4503-8e65-3af1f7329d1f"
    private let ringNotify = "bae80013-4f05-4503-8e65-3af1f7329d1f"

    @MainActor
    func testDeniedAuthorizationBlocksBothEntryPointsAndGrantAllowsRetry() async throws {
        let peer = glasses(.right)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        central.authorization = .denied

        await assertUnavailable("Bluetooth access is denied. Allow access in Settings.") { try await transport.startScan() }
        await assertUnavailable("Bluetooth access is denied. Allow access in Settings.") { try await transport.connect(peer.device) }
        assertNoAdmission(central)

        central.authorization = .allowedAlways
        try await transport.startScan()
        let connection = try await transport.connect(peer.device)
        XCTAssertEqual(connection.role, .right)
        XCTAssertEqual(central.scanStarts, 1)
        XCTAssertEqual(central.retrievals, [peer.identifier])
        XCTAssertEqual(central.connects, [peer.identifier])
        await transport.close()
    }

    @MainActor
    func testAdapterStateRejectsBothEntryPointsBeforeCentralWork() async throws {
        let peer = glasses(.right)
        for (state, detail): (CBManagerState, String) in [
            (.poweredOff, "Bluetooth is off. Turn it on in Settings."),
            (.unsupported, "Bluetooth is unavailable on this device."),
            (.unauthorized, "Bluetooth access is denied. Allow access in Settings."),
        ] {
            let central = FakeCentral(peers: [peer])
            central.state = state
            let transport = makeTransport(central)
            await assertUnavailable(detail) { try await transport.connect(peer.device) }
            await assertUnavailable(detail) { try await transport.startScan() }
            assertNoAdmission(central)
        }
    }

    @MainActor
    func testUnknownAdapterWaitsBeforeEitherEntryPointDispatches() async throws {
        let peer = glasses(.right)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)

        for shouldScan in [true, false] {
            central.state = .unknown
            central.onAuthorizationRead = {
                Task { @MainActor in
                    self.assertNoAdmission(central)
                    central.updateState(.unknown)
                    self.assertNoAdmission(central)
                    central.updateState(.unsupported)
                }
            }
            let detail = "Bluetooth is unavailable on this device."
            if shouldScan {
                await assertUnavailable(detail) { try await transport.startScan() }
            } else {
                await assertUnavailable(detail) { try await transport.connect(peer.device) }
            }
            assertNoAdmission(central)
        }
    }

    @MainActor
    func testCloseDrainsPendingAccessAndRejectsNewScanAndConnect() async throws {
        let peer = glasses(.right)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        central.state = .unknown
        let first = expectation(description: "scan checked adapter access")
        central.onAuthorizationRead = { first.fulfill() }
        let scan = Task { try await transport.startScan() }
        await fulfillment(of: [first], timeout: 1)

        let second = expectation(description: "connect checked adapter access")
        central.onAuthorizationRead = { second.fulfill() }
        let connect = Task { try await transport.connect(peer.device) }
        await fulfillment(of: [second], timeout: 1)

        await transport.close()
        central.updateState(.poweredOn)
        await assertClosed { try await scan.value }
        await assertClosed { try await connect.value }
        await assertClosed { try await transport.startScan() }
        await assertClosed { try await transport.connect(peer.device) }
        assertNoAdmission(central)
    }

    @MainActor
    func testStopScanDispatchesOnceAfterDeliveryAndAllowsNewOwner() async throws {
        let peer = glasses(.right)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        var discoveries: [Device] = []
        transport.onEvent = { if case let .device(device) = $0 { discoveries.append(device) } }

        try await transport.startScan()
        do {
            try await transport.startScan()
            XCTFail("An active scan must reject a second owner")
        } catch TransportError.operationInProgress {}
        central.advertise(peer, rssi: -65)
        central.advertise(peer, rssi: -64)
        try await transport.stopScan()
        try await transport.stopScan()
        central.advertise(peer, rssi: -58)
        XCTAssertEqual(central.scanStarts, 1)
        XCTAssertEqual(central.scanStops, 1)
        XCTAssertEqual(discoveries, [
            Device(id: peer.device.id, name: peer.device.name, role: .right, rssi: -65),
        ])

        try await transport.startScan()
        central.advertise(peer, rssi: -57)
        XCTAssertEqual(discoveries.map { $0.rssi }, [-65, -57])
        await transport.close()
        XCTAssertEqual(central.scanStarts, 2)
        XCTAssertEqual(central.scanStops, 2)
    }

    @MainActor
    func testRightLinkInventoryControlReadAndAcknowledgedSubscription() async throws {
        let peer = glasses(.right)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        let connection = try await transport.connect(peer.device)
        let primary = try XCTUnwrap(peer.services?.first)
        let write = try peer.characteristic(writer, in: control)
        let updates = try peer.characteristic(notify, in: control)
        XCTAssertEqual(connection.role, .right)
        XCTAssertEqual(connection.mtu, 247)
        XCTAssertEqual(peer.characteristicDiscoveries, [primary])
        XCTAssertEqual(try transport.characteristicInventory(connection), [control: [writer, notify]])

        var received: [Notification] = []
        transport.onEvent = { if let notification = Notification($0) { received.append(notification) } }
        try await transport.subscribe(connection, characteristic: notify, enabled: true)
        let bytes = Data([0xaa, 0x21, 0x00, 0xff, 0x7f, 0x80])
        peer.deliver(bytes, on: updates)
        XCTAssertEqual(received, [Notification(connection.id, notify, bytes)])

        try await transport.subscribe(connection, characteristic: notify, enabled: false)
        peer.deliver(Data([1]), on: updates)
        XCTAssertEqual(received.count, 1)

        try await transport.subscribe(connection, characteristic: writer, enabled: true)
        try await transport.subscribe(connection, characteristic: writer, enabled: true)
        do {
            try await transport.subscribe(connection, characteristic: "5401", enabled: true)
            XCTFail("An abbreviated UUID must not be dispatched")
        } catch TransportError.characteristicUnavailable("5401") {}
        XCTAssertEqual(peer.notifications.map { $0.characteristic }, [updates, updates, write])
        XCTAssertEqual(peer.notifications.map { $0.enabled }, [true, false, true])

        // CoreBluetooth uses the same callback for reads and notifications.
        do {
            _ = try await transport.read(connection, characteristic: writer)
            XCTFail("Reading an actively notifying characteristic is ambiguous")
        } catch TransportError.operationInProgress {}
        XCTAssertTrue(peer.reads.isEmpty)

        try await transport.subscribe(connection, characteristic: writer, enabled: false)
        peer.onRead = { target in peer.deliver(bytes, on: target) }
        let result = try await transport.read(connection, characteristic: writer.uppercased())
        XCTAssertEqual(peer.reads, [write])
        XCTAssertEqual(result, bytes)
        peer.onRead = nil

        try await transport.subscribe(connection, characteristic: writer, enabled: true)
        try await transport.disconnect(connection)
        try await transport.disconnect(connection)
        XCTAssertEqual(central.cancels, [peer.identifier])
        XCTAssertNil(peer.delegate)
        XCTAssertThrowsError(try transport.characteristicInventory(connection)) { error in
            guard case TransportError.connectionClosed = error else { return XCTFail("\(error)") }
        }
        assertStaleNotificationsIgnored(transport, peer: peer, updates: [write])

        peer.services = glasses(.right).services
        let replacement = try await transport.connect(peer.device)
        XCTAssertNotEqual(replacement.id, connection.id)
        transport.didDisconnectPeer(peer, error: nil)
        let replacementWrite = try peer.characteristic(writer, in: control)
        try await transport.subscribe(replacement, characteristic: writer, enabled: true)
        transport.onEvent = { if let notification = Notification($0) { received.append(notification) } }
        peer.deliver(Data([0xee]), on: write)
        peer.deliver(bytes, on: replacementWrite)
        XCTAssertEqual(received, [
            Notification(connection.id, notify, bytes),
            Notification(replacement.id, writer, bytes),
        ])
        try await transport.disconnect(replacement)
        XCTAssertEqual(central.cancels, [peer.identifier, peer.identifier])
    }

    @MainActor
    func testLeftMainAndRawSubscriptionsRouteIndependentPayloadsAndCloseWithScan() async throws {
        let peer = glasses(.left)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        try await transport.startScan()
        let connection = try await transport.connect(peer.device)
        let main = try peer.characteristic(notify, in: control)
        let raw = try peer.characteristic(rawNotify, in: rawService)
        let mainBytes = Data([0x10, 0x20])
        let rawBytes = Data([0x30, 0x40, 0x50])
        var received: [Notification] = []
        transport.onEvent = { if let notification = Notification($0) { received.append(notification) } }

        try await transport.subscribe(connection, characteristic: notify, enabled: true)
        try await transport.subscribe(connection, characteristic: rawNotify, enabled: true)
        XCTAssertEqual(peer.notifications.map { $0.characteristic }, [main, raw])
        XCTAssertEqual(peer.notifications.map { $0.enabled }, [true, true])
        peer.deliver(mainBytes, on: main)
        peer.deliver(rawBytes, on: raw)
        XCTAssertEqual(received, [
            Notification(connection.id, notify, mainBytes),
            Notification(connection.id, rawNotify, rawBytes),
        ])

        await transport.close()
        await transport.close()
        XCTAssertEqual(central.cancels, [peer.identifier])
        XCTAssertEqual(central.scanStops, 1)
        XCTAssertNil(peer.delegate)
        assertStaleNotificationsIgnored(transport, peer: peer, updates: [main, raw])
    }

    @MainActor
    func testCoexistingG2AndRingReadExactTargetsAndRingSurvivesG2Disconnect() async throws {
        let g2 = glasses(.right, includeDecoy: true)
        let ring = ring()
        let central = FakeCentral(peers: [g2, ring])
        let transport = makeTransport(central)
        let g2Connection = try await transport.connect(g2.device)
        let ringConnection = try await transport.connect(ring.device)
        XCTAssertNotEqual(g2Connection.id, ringConnection.id)
        let g2Write = try g2.characteristic(writer, in: control)
        let ringWrite = try ring.characteristic(ringWriter, in: ringService)
        let g2Bytes = Data([0x00, 0xff, 0xaa])
        let ringBytes = Data([0x00, 0x80, 0xbb])
        let g2Issued = expectation(description: "G2 read issued")
        let ringIssued = expectation(description: "R1 read issued")
        g2.onRead = { _ in g2Issued.fulfill() }
        ring.onRead = { _ in ringIssued.fulfill() }

        async let g2Read = transport.read(g2Connection, characteristic: writer)
        async let ringRead = transport.read(ringConnection, characteristic: ringWriter)
        await fulfillment(of: [g2Issued, ringIssued], timeout: 1)
        XCTAssertEqual(g2.reads, [g2Write])
        XCTAssertEqual(ring.reads, [ringWrite])
        g2.deliver(Data([0xde]), on: ringWrite)
        ring.deliver(Data([0xad]), on: g2Write)
        g2.deliver(g2Bytes, on: g2Write)
        ring.deliver(ringBytes, on: ringWrite)
        let values = try await [g2Read, ringRead]
        XCTAssertEqual(values, [g2Bytes, ringBytes])
        g2.onRead = nil

        let afterDisconnect = Data([0x57])
        ring.onRead = { _ in ring.deliver(afterDisconnect, on: ringWrite) }
        try await transport.disconnect(g2Connection)
        await assertClosed { try await transport.read(g2Connection, characteristic: self.writer) }
        let remaining = try await transport.read(ringConnection, characteristic: ringWriter)
        XCTAssertEqual(remaining, afterDisconnect)
        XCTAssertEqual(ring.reads, [ringWrite, ringWrite])
        XCTAssertEqual(central.cancels, [g2.identifier])
        ring.onRead = nil
        try await transport.disconnect(ringConnection)
    }

    @MainActor
    func testCoexistingLinksRouteNotificationsAndRingWritesSurviveG2Teardown() async throws {
        let g2 = glasses(.right)
        let ring = ring()
        let central = FakeCentral(peers: [g2, ring])
        let transport = makeTransport(central)
        let g2Connection = try await transport.connect(g2.device)
        let ringConnection = try await transport.connect(ring.device)
        let g2Updates = try g2.characteristic(notify, in: control)
        let ringUpdates = try ring.characteristic(ringNotify, in: ringService)
        let g2Write = try g2.characteristic(writer, in: control)
        let ringWrite = try ring.characteristic(ringWriter, in: ringService)
        try await transport.subscribe(g2Connection, characteristic: notify, enabled: true)
        try await transport.subscribe(ringConnection, characteristic: ringNotify, enabled: true)
        XCTAssertEqual(g2.notifications.map { $0.characteristic }, [g2Updates])
        XCTAssertEqual(ring.notifications.map { $0.characteristic }, [ringUpdates])

        let written = expectation(description: "G2 write awaits a native acknowledgement")
        g2.onWrite = { _ in written.fulfill() }
        let pending = Task {
            try await transport.write(g2Connection, characteristic: writer, data: Data([1, 2, 3]), withResponse: true)
        }
        await fulfillment(of: [written], timeout: 1)
        try await transport.write(ringConnection, characteristic: ringWriter, data: Data([9, 8, 7]), withResponse: false)

        var received: [Notification] = []
        transport.onEvent = { if let notification = Notification($0) { received.append(notification) } }
        g2.deliver(Data([0xaa]), on: g2Updates)
        ring.deliver(Data([0xbb]), on: ringUpdates)
        try await transport.disconnect(g2Connection)
        await assertClosed { try await pending.value }
        transport.didWriteValue(g2, characteristic: g2Write, error: nil)
        try await transport.write(ringConnection, characteristic: ringWriter, data: Data([4]), withResponse: false)

        XCTAssertEqual(g2.writes.map { $0.characteristic }, [g2Write])
        XCTAssertEqual(g2.writes.map { $0.data }, [Data([1, 2, 3])])
        XCTAssertEqual(ring.writes.map { $0.characteristic }, [ringWrite, ringWrite])
        XCTAssertEqual(ring.writes.map { $0.data }, [Data([9, 8, 7]), Data([4])])
        XCTAssertEqual(received, [
            Notification(g2Connection.id, notify, Data([0xaa])),
            Notification(ringConnection.id, ringNotify, Data([0xbb])),
        ])
        XCTAssertEqual(central.cancels, [g2.identifier])
        assertStaleNotificationsIgnored(transport, peer: g2, updates: [g2Updates])
        try await transport.disconnect(ringConnection)
    }

    @MainActor
    func testIncompleteAppProfilesCancelBeforeAnySubscription() async throws {
        let controlProfile = service(control, [(writer, .writeWithoutResponse), (notify, .notify)])
        let rightCases: [([CBService], String)] = [
            ([service("180F", [])], writer),
            ([service(control, [(notify, .notify)])], writer),
            ([service(control, [(writer, .writeWithoutResponse)])], notify),
            ([service("1234", [(writer, .writeWithoutResponse), (notify, .notify)])], writer),
            ([service(control, [("5401", .writeWithoutResponse), (notify, .notify)])], writer),
        ]
        let cases = rightCases.map { (DeviceRole.right, $0.0, $0.1) } + [
            (.left, [controlProfile], rawNotify),
            (.left, [controlProfile, service(rawService, [])], rawNotify),
        ]
        for (role, services, missing) in cases {
            let peer = FakePeer(name: role.title, role: role, services: services)
            let central = FakeCentral(peers: [peer])
            let transport = makeTransport(central)
            do {
                _ = try await transport.connect(peer.device)
                XCTFail("Incomplete profile became ready: \(role), \(missing)")
            } catch TransportError.characteristicUnavailable(let uuid) {
                XCTAssertEqual(uuid, missing)
            }
            XCTAssertEqual(central.cancels, [peer.identifier])
            XCTAssertTrue(peer.notifications.isEmpty)
            XCTAssertNil(peer.delegate)
        }

        let peer = FakePeer(name: "Even R1", role: .ring, services: [])
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        do {
            _ = try await transport.connect(peer.device)
            XCTFail("Empty R1 service list became ready")
        } catch TransportError.deviceUnavailable {}
        XCTAssertEqual(central.cancels, [peer.identifier])
        XCTAssertTrue(peer.characteristicDiscoveries.isEmpty)
        XCTAssertTrue(peer.notifications.isEmpty)
        XCTAssertNil(peer.delegate)
    }

    @MainActor
    func testReadyNotificationErrorCancelsBothRoutesAndFencesLaterWrite() async throws {
        let peer = glasses(.left)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        let connection = try await transport.connect(peer.device)
        let main = try peer.characteristic(notify, in: control)
        let raw = try peer.characteristic(rawNotify, in: rawService)
        try await transport.subscribe(connection, characteristic: notify, enabled: true)
        try await transport.subscribe(connection, characteristic: rawNotify, enabled: true)
        var losses: [String] = []
        transport.onEvent = { event in
            if case let .disconnected(id, reason, _) = event {
                XCTAssertEqual(id, connection.id)
                losses.append(reason)
            }
        }

        let failure = NSError(domain: "test", code: 1, userInfo: [NSLocalizedDescriptionKey: "notification failed"])
        transport.didUpdateValue(peer, characteristic: raw, value: nil, error: failure)
        XCTAssertEqual(losses, ["notification failed"])
        XCTAssertEqual(central.cancels, [peer.identifier])
        XCTAssertNil(peer.delegate)
        await assertClosed {
            try await transport.write(connection, characteristic: self.writer, data: Data([1]), withResponse: false)
        }
        XCTAssertTrue(peer.writes.isEmpty)
        assertStaleNotificationsIgnored(transport, peer: peer, updates: [main, raw])
    }

    @MainActor
    func testCancelledConnectAndDiscoveryWaitForTerminalCallbackBeforeRetry() async throws {
        for duringDiscovery in [false, true] {
            let peer = glasses(.right)
            let central = FakeCentral(peers: [peer])
            let transport = makeTransport(central)
            let admitted = expectation(description: duringDiscovery ? "service discovery dispatched" : "connect dispatched")
            central.finishCancellation = false
            if duringDiscovery {
                peer.onDiscoverServices = { admitted.fulfill() }
            } else {
                central.onConnect = { _ in admitted.fulfill() }
            }

            let connecting = Task { try await transport.connect(peer.device) }
            await fulfillment(of: [admitted], timeout: 1)
            connecting.cancel()
            do {
                _ = try await connecting.value
                XCTFail("A cancelled attempt became ready")
            } catch is CancellationError {}
            XCTAssertEqual(central.cancels, [peer.identifier])
            XCTAssertNotNil(peer.delegate)
            do {
                _ = try await transport.connect(peer.device)
                XCTFail("A second attempt reused a peripheral before terminal disconnect")
            } catch TransportError.operationInProgress {}

            // Complete the old successful callback while the transport is closing.
            peer.state = .connected
            if duringDiscovery {
                transport.didDiscoverServices(peer, error: nil)
            } else {
                transport.didConnectPeer(peer)
                XCTAssertEqual(peer.serviceDiscoveries, 0)
            }
            XCTAssertTrue(peer.characteristicDiscoveries.isEmpty)
            XCTAssertTrue(peer.notifications.isEmpty)
            central.disconnect(peer)
            XCTAssertNil(peer.delegate)

            central.onConnect = nil
            peer.onDiscoverServices = nil
            central.finishCancellation = true
            let replacement = try await transport.connect(peer.device)
            let expected = Data([0x44])
            peer.onRead = { peer.deliver(expected, on: $0) }
            let value = try await transport.read(replacement, characteristic: writer)
            XCTAssertEqual(value, expected)
            peer.onRead = nil
            try await transport.disconnect(replacement)
        }
    }

    @MainActor
    func testConnectionAndDiscoveryFailuresReleasePeerAndPreserveCause() async throws {
        let peer = glasses(.right)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        for failureDuringDiscovery in [false, true] {
            let reason = failureDuringDiscovery ? "discovery failed" : "connection failed"
            let failure = NSError(domain: "test", code: 1, userInfo: [NSLocalizedDescriptionKey: reason])
            if failureDuringDiscovery {
                central.onConnect = nil
                peer.onDiscoverServices = { transport.didDiscoverServices(peer, error: failure) }
            } else {
                central.onConnect = { peer in
                    peer.state = .disconnected
                    transport.didFailToConnectPeer(peer, error: failure)
                }
            }
            do {
                _ = try await transport.connect(peer.device)
                XCTFail("Failed connection became ready")
            } catch {
                XCTAssertEqual(error as NSError, failure)
            }
            XCTAssertNil(peer.delegate)
            XCTAssertTrue(peer.notifications.isEmpty)
            XCTAssertEqual(central.cancels, failureDuringDiscovery ? [peer.identifier] : [])
        }
        peer.onDiscoverServices = nil
        let replacement = try await transport.connect(peer.device)
        XCTAssertEqual(try transport.characteristicInventory(replacement), [control: [writer, notify]])
        try await transport.disconnect(replacement)
    }

    @MainActor
    func testRemoteDropDuringDiscoveryOrReadyReleasesPeerAndReportsOneReadyLoss() async throws {
        let peer = glasses(.right)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        let failure = NSError(domain: "test", code: 1, userInfo: [NSLocalizedDescriptionKey: "remote drop"])
        var losses: [(id: String, reason: String)] = []
        transport.onEvent = { if case let .disconnected(id, reason, _) = $0 { losses.append((id, reason)) } }
        peer.onDiscoverServices = { central.disconnect(peer, error: failure) }
        do {
            _ = try await transport.connect(peer.device)
            XCTFail("A dropped peer became ready")
        } catch {
            XCTAssertEqual(error as NSError, failure)
        }
        XCTAssertNil(peer.delegate)
        XCTAssertTrue(peer.characteristicDiscoveries.isEmpty)
        XCTAssertTrue(peer.notifications.isEmpty)
        XCTAssertTrue(losses.isEmpty)

        peer.onDiscoverServices = nil
        let first = try await transport.connect(peer.device)
        central.disconnect(peer, error: failure)
        central.disconnect(peer, error: NSError(domain: "duplicate", code: 2))
        XCTAssertEqual(losses.map { $0.id }, [first.id])
        XCTAssertEqual(losses.map { $0.reason }, ["remote drop"])
        XCTAssertNil(peer.delegate)
        XCTAssertTrue(central.cancels.isEmpty)
        let replacement = try await transport.connect(peer.device)
        XCTAssertNotEqual(replacement.id, first.id)
        XCTAssertEqual(try transport.characteristicInventory(replacement), [control: [writer, notify]])
        try await transport.disconnect(replacement)
    }

    @MainActor
    func testConnectWaitsForAdapterDeadlineWithoutCentralWork() async {
        let peer = glasses(.right)
        let central = FakeCentral(peers: [peer])
        central.state = .unknown
        let transport = makeTransport(central)
        do {
            _ = try await transport.connect(peer.device)
            XCTFail("Unknown adapter state must time out")
        } catch TransportError.bluetoothUnavailable(let detail) {
            XCTAssertEqual(detail, "Bluetooth did not become ready. Try again.")
        } catch { XCTFail("Unexpected error: \(error)") }
        assertNoAdmission(central)
        await transport.close()
    }

    @MainActor
    func testPendingReadyDisconnectBlocksRetryUntilTerminalThenReplacementWrites() async throws {
        let peer = glasses(.right)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        let first = try await transport.connect(peer.device)
        central.finishCancellation = false
        let disconnect = Task { try await transport.disconnect(first) }
        let deadline = Date().addingTimeInterval(2)
        while central.cancels.isEmpty && Date() < deadline { await Task.yield() }
        XCTAssertEqual(central.cancels, [peer.identifier])
        do { _ = try await transport.connect(peer.device); XCTFail("Retry before terminal callback must fail") }
        catch TransportError.operationInProgress { }
        central.disconnect(peer)
        try await disconnect.value
        central.finishCancellation = true
        let replacement = try await transport.connect(peer.device)
        XCTAssertNotEqual(first.id, replacement.id)
        try await transport.write(replacement, characteristic: writer, data: Data([1, 2]), withResponse: false)
        XCTAssertEqual(peer.writes.last?.data, Data([1, 2]))
        await transport.close()
    }

    @MainActor
    func testWriteDeadlineCancelsNativePeerAndFencesNotifications() async throws {
        let peer = glasses(.left)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        let connection = try await transport.connect(peer.device)
        let main = try peer.characteristic(notify, in: control)
        let raw = try peer.characteristic(rawNotify, in: rawService)
        try await transport.subscribe(connection, characteristic: notify, enabled: true)
        try await transport.subscribe(connection, characteristic: rawNotify, enabled: true)
        do {
            try await transport.write(connection, characteristic: writer, data: Data([1]), withResponse: true)
            XCTFail("A missing write callback must time out")
        } catch BluetoothOperationError.writeTimeout { }
        XCTAssertEqual(central.cancels, [peer.identifier])
        XCTAssertNil(peer.delegate)
        assertStaleNotificationsIgnored(transport, peer: peer, updates: [main, raw])
        await transport.close()
    }

    @MainActor
    func testRingBootloaderInventoryRejectsAppProfileButSupportsFirmwareControl() async throws {
        let controlUUID = "8ec90001-f315-4f60-9fb8-838830daea50"
        let packetUUID = "8ec90002-f315-4f60-9fb8-838830daea50"
        let buttonlessUUID = "8ec90003-f315-4f60-9fb8-838830daea50"
        let peer = FakePeer(name: "Even R1", role: .ring, services: [
            service("FE59", [(controlUUID, [.write, .notify]), (packetUUID, .writeWithoutResponse)])
        ])
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        do { _ = try await transport.connect(peer.device); XCTFail("App profile must reject bootloader-only services") }
        catch TransportError.characteristicUnavailable { }
        let connection = try await transport.connectFirmware(peer.device)
        XCTAssertEqual(connection.role, .ring)
        XCTAssertFalse(try transport.hasCharacteristic(connection, characteristic: buttonlessUUID))
        XCTAssertTrue(try transport.hasCharacteristic(connection, characteristic: controlUUID))
        XCTAssertTrue(try transport.hasCharacteristic(connection, characteristic: packetUUID))
        XCTAssertTrue(peer.notifications.isEmpty)
        try await transport.subscribe(connection, characteristic: controlUUID, enabled: true)
        XCTAssertEqual(peer.notifications.count, 1)
        do { try await transport.subscribe(connection, characteristic: ringNotify, enabled: true); XCTFail("Missing app notification must not subscribe") }
        catch TransportError.characteristicUnavailable { }
        XCTAssertEqual(peer.notifications.count, 1)
        await transport.close()
    }

    @MainActor
    func testSessionSubscriptionErrorCancelsNativeLinkDuringSetup() async throws {
        let peer = glasses(.right)
        let central = FakeCentral(peers: [peer])
        let transport = makeTransport(central)
        let client = EvenRealitiesClient(transport: transport)
        let expected = try peer.characteristic(notify, in: control)
        peer.notificationError = NSError(domain: "test", code: 1, userInfo: [NSLocalizedDescriptionKey: "CCCD enable failed private-test-token"])

        client.startScan()
        await client.waitForTransportIdle()
        central.advertise(peer, rssi: -65)
        client.connect(peer.device)
        await client.waitForTransportIdle()

        let link = try XCTUnwrap(client.snapshot.links.first { $0.role == .g2Right })
        XCTAssertEqual(link.phase, .failed)
        XCTAssertEqual(link.error, "connection_lost")
        XCTAssertFalse(String(describing: link).contains("private-test-token"))
        XCTAssertFalse((client.error ?? "").contains("private-test-token"))
        XCTAssertFalse(String(describing: client.diagnostics).contains("private-test-token"))
        XCTAssertEqual(peer.notifications.map { $0.characteristic }, [expected])
        XCTAssertTrue(peer.writes.isEmpty)
        XCTAssertEqual(central.cancels, [peer.identifier])
        XCTAssertNil(peer.delegate)
        await client.close()
    }

    @MainActor
    private func assertUnavailable<T>(_ expected: String, file: StaticString = #filePath, line: UInt = #line,
                                      _ operation: () async throws -> T) async {
        do {
            _ = try await operation()
            XCTFail("Expected Bluetooth admission to fail", file: file, line: line)
        } catch TransportError.bluetoothUnavailable(let detail) {
            XCTAssertEqual(detail, expected, file: file, line: line)
        } catch {
            XCTFail("Unexpected error: \(error)", file: file, line: line)
        }
    }

    @MainActor
    private func assertClosed<T>(file: StaticString = #filePath, line: UInt = #line,
                                 _ operation: () async throws -> T) async {
        do {
            _ = try await operation()
            XCTFail("Expected a closed connection", file: file, line: line)
        } catch TransportError.connectionClosed {
        } catch {
            XCTFail("Unexpected error: \(error)", file: file, line: line)
        }
    }

    @MainActor
    private func assertNoAdmission(_ central: FakeCentral, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(central.scanStarts, 0, file: file, line: line)
        XCTAssertTrue(central.retrievals.isEmpty, file: file, line: line)
        XCTAssertTrue(central.connects.isEmpty, file: file, line: line)
    }

    @MainActor
    private func assertStaleNotificationsIgnored(_ transport: BluetoothTransport, peer: FakePeer,
                                                 updates: [CBCharacteristic]) {
        transport.onEvent = { event in
            if case .notification = event { XCTFail("Retired link delivered a notification") }
        }
        // Model a queued callback carrying the old subscribed characteristic.
        peer.state = .connected
        for update in updates {
            XCTAssertTrue(peer.isNotifying(update))
            transport.didUpdateValue(peer, characteristic: update, value: Data([0xee]), error: nil)
        }
        peer.state = .disconnected
    }

    @MainActor
    private func makeTransport(_ central: FakeCentral) -> BluetoothTransport {
        let transport = BluetoothTransport(central: central)
        central.transport = transport
        return transport
    }

    @MainActor
    private func glasses(_ role: DeviceRole, includeDecoy: Bool = false) -> FakePeer {
        var services = [service(control, [
            (writer, [.read, .write, .writeWithoutResponse, .notify]), (notify, .notify),
        ])]
        if role == .left { services.append(service(rawService, [(rawNotify, .notify)])) }
        if includeDecoy { services.insert(service("180F", [(writer, .read)]), at: 0) }
        let side = role == .left ? "L" : "R"
        return FakePeer(name: "Even G2_S21_\(side)_0201", role: role, services: services)
    }

    @MainActor
    private func ring() -> FakePeer {
        FakePeer(name: "Even R1", role: .ring, services: [
            service(ringService, [(ringWriter, [.read, .write, .writeWithoutResponse]), (ringNotify, .notify)]),
        ])
    }

    private func service(_ uuid: String, _ characteristics: [(String, CBCharacteristicProperties)]) -> CBMutableService {
        let service = CBMutableService(type: CBUUID(string: uuid), primary: true)
        service.characteristics = characteristics.map { uuid, properties in
            CBMutableCharacteristic(type: CBUUID(string: uuid), properties: properties, value: nil, permissions: [.readable, .writeable])
        }
        return service
    }
}

private struct Notification: Equatable {
    let id: String
    let characteristic: String
    let value: Data

    init(_ id: String, _ characteristic: String, _ value: Data) {
        self.id = id
        self.characteristic = characteristic
        self.value = value
    }

    init?(_ event: TransportEvent) {
        guard case let .notification(id, characteristic, value, _) = event else { return nil }
        self.init(id, characteristic, value)
    }
}

@MainActor
private final class FakeCentral: BluetoothCentral {
    weak var transport: BluetoothTransport?
    var state: CBManagerState = .poweredOn
    var authorization: CBManagerAuthorization = .allowedAlways
    var onAuthorizationRead: (() -> Void)?
    var onConnect: ((FakePeer) -> Void)?
    var finishCancellation = true
    private(set) var scanStarts = 0
    private(set) var scanStops = 0
    private(set) var retrievals: [UUID] = []
    private(set) var connects: [UUID] = []
    private(set) var cancels: [UUID] = []
    private let peers: [FakePeer]

    init(peers: [FakePeer]) { self.peers = peers }

    var accessAuthorization: CBManagerAuthorization {
        let callback = onAuthorizationRead
        onAuthorizationRead = nil
        callback?()
        return authorization
    }

    func updateState(_ state: CBManagerState) {
        self.state = state
        transport?.adapterDidUpdate(state: state, authorization: authorization)
    }

    func startUnfilteredScan() { scanStarts += 1 }
    func stopScan() { scanStops += 1 }

    func advertise(_ peer: FakePeer, rssi: Int) {
        transport?.didDiscoverPeer(peer, advertisedName: nil, rssi: rssi)
    }

    func retrievePeripheral(id: UUID) -> (any BluetoothPeripheral)? {
        retrievals.append(id)
        return peers.first { $0.identifier == id }
    }

    func connectPeer(_ peripheral: any BluetoothPeripheral) {
        connects.append(peripheral.identifier)
        guard let peer = peripheral as? FakePeer else { return XCTFail("Expected a fake peer") }
        if let onConnect {
            onConnect(peer)
        } else {
            peer.state = .connected
            transport?.didConnectPeer(peer)
        }
    }

    func cancelPeer(_ peripheral: any BluetoothPeripheral) {
        cancels.append(peripheral.identifier)
        guard let peer = peripheral as? FakePeer else { return XCTFail("Expected a fake peer") }
        if finishCancellation { disconnect(peer) }
    }

    func disconnect(_ peer: FakePeer, error: Error? = nil) {
        peer.state = .disconnected
        transport?.didDisconnectPeer(peer, error: error)
    }
}

@MainActor
private final class FakePeer: BluetoothPeripheral {
    var identifier: UUID { UUID(uuidString: device.id)! }
    var name: String? { device.name }
    let device: Device
    var services: [CBService]?
    var state: CBPeripheralState = .disconnected
    weak var delegate: (any CBPeripheralDelegate)?
    var canSendWriteWithoutResponse: Bool { true }
    var onRead: ((CBCharacteristic) -> Void)?
    var onWrite: ((CBCharacteristic) -> Void)?
    var onDiscoverServices: (() -> Void)?
    var notificationError: Error?
    private(set) var serviceDiscoveries = 0
    private(set) var characteristicDiscoveries: [CBService] = []
    private(set) var reads: [CBCharacteristic] = []
    private(set) var writes: [(characteristic: CBCharacteristic, data: Data)] = []
    private(set) var notifications: [(characteristic: CBCharacteristic, enabled: Bool)] = []
    private var notifying: Set<ObjectIdentifier> = []
    private var transport: BluetoothTransport? { delegate as? BluetoothTransport }

    init(name: String, role: DeviceRole, services: [CBService]) {
        device = Device(id: UUID().uuidString, name: name, role: role)
        self.services = services
    }

    func characteristic(_ uuid: String, in service: String) throws -> CBCharacteristic {
        try XCTUnwrap(services?.first { $0.uuid == CBUUID(string: service) }?.characteristics?.first {
            $0.uuid == CBUUID(string: uuid)
        })
    }

    func discoverServices(_ serviceUUIDs: [CBUUID]?) {
        XCTAssertNil(serviceUUIDs)
        serviceDiscoveries += 1
        if let onDiscoverServices {
            onDiscoverServices()
        } else {
            transport?.didDiscoverServices(self, error: nil)
        }
    }

    func discoverCharacteristics(_ characteristicUUIDs: [CBUUID]?, for service: CBService) {
        XCTAssertNil(characteristicUUIDs)
        characteristicDiscoveries.append(service)
        transport?.didDiscoverCharacteristics(self, service: service, error: nil)
    }

    func setNotifyValue(_ enabled: Bool, for characteristic: CBCharacteristic) {
        notifications.append((characteristic, enabled))
        if notificationError == nil {
            let identity = ObjectIdentifier(characteristic)
            if enabled { notifying.insert(identity) } else { notifying.remove(identity) }
        }
        transport?.didUpdateNotificationState(self, characteristic: characteristic, error: notificationError)
    }

    func isNotifying(_ characteristic: CBCharacteristic) -> Bool {
        notifying.contains(ObjectIdentifier(characteristic))
    }

    func readValue(for characteristic: CBCharacteristic) {
        reads.append(characteristic)
        onRead?(characteristic)
    }

    func deliver(_ data: Data, on characteristic: CBCharacteristic) {
        transport?.didUpdateValue(self, characteristic: characteristic, value: data, error: nil)
    }

    func writeValue(_ data: Data, for characteristic: CBCharacteristic, type: CBCharacteristicWriteType) {
        writes.append((characteristic, data))
        onWrite?(characteristic)
    }

    func maximumWriteValueLength(for type: CBCharacteristicWriteType) -> Int { 244 }
}
#endif
