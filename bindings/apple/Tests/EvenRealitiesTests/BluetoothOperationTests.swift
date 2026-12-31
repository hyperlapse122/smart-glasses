#if canImport(CoreBluetooth)
import CoreBluetooth
import XCTest
@testable import EvenRealities

@MainActor
final class BluetoothOperationTests: XCTestCase {
    private typealias Link = BluetoothLink<NSObject, NSObject, NSObject>

    private let control = "00002760-08c2-11e1-9073-0e8ac72e5450"
    private let writer = "00002760-08c2-11e1-9073-0e8ac72e5401"
    private let notify = "00002760-08c2-11e1-9073-0e8ac72e5402"
    private let rawService = "00002760-08c2-11e1-9073-0e8ac72e6450"
    private let rawNotify = "00002760-08c2-11e1-9073-0e8ac72e6402"
    private let ringService = "bae80001-4f05-4503-8e65-3af1f7329d1f"
    private let ringWriter = "bae80012-4f05-4503-8e65-3af1f7329d1f"
    private let ringNotify = "bae80013-4f05-4503-8e65-3af1f7329d1f"

    func testScanOwnershipStopAndAdvertisementAdmission() throws {
        var scan = BluetoothScan()
        let abandoned = try scan.reserve()
        XCTAssertThrowsError(try scan.reserve()) {
            guard case TransportError.operationInProgress = $0 else { return XCTFail("\($0)") }
        }
        scan.stop()

        let active = try scan.reserve()
        XCTAssertThrowsError(try scan.start(abandoned)) { XCTAssertTrue($0 is CancellationError) }
        try scan.start(active)
        XCTAssertThrowsError(try scan.reserve())
        let names: [(String, DeviceRole)] = [("Even G2_PAIR_R", .right), ("Even G2_PAIR_L", .left), ("B210_RING_DEMO", .ring)]
        let ids = names.map { _ in UUID() }
        for ((name, role), id) in zip(names, ids) {
            XCTAssertNil(scan.discover(id: id, name: "Random Speaker", rssi: -20))
            XCTAssertEqual(scan.discover(id: id, name: name, rssi: -33),
                           Device(id: id.uuidString, name: name, role: role, rssi: -33))
            XCTAssertNil(scan.discover(id: id, name: name, rssi: -34))
        }
        scan.stop()
        XCTAssertNil(scan.discover(id: ids[0], name: names[0].0, rssi: -33))
        try scan.start(scan.reserve())
        XCTAssertNotNil(scan.discover(id: ids[0], name: names[0].0, rssi: -33))
    }

    func testWriteQueueBoundsOrdersAndRecoversFromAckFailure() async throws {
        let queue = BluetoothWriteQueue(limit: 2, timeout: .seconds(5))
        let link = try readyLink()
        let target = try XCTUnwrap(link.characteristic(writer))
        let issued = expectation(description: "First write issued")
        var order: [Int] = []
        let first = await launch {
            try await queue.write { id in
                try await link.sendWrite(id, to: target, withResponse: true, canSend: { true }) {
                    order.append(1)
                    issued.fulfill()
                }
            } invalidate: { link.startClosing($0) }
        }
        await fulfillment(of: [issued], timeout: 1)
        let second = await launch {
            try await queue.write { _ in order.append(2) } invalidate: { link.startClosing($0) }
        }
        let third = await launch {
            try await queue.write { _ in order.append(3) } invalidate: { link.startClosing($0) }
        }
        do {
            try await queue.write { _ in XCTFail("Overflow reached the peripheral") } invalidate: { _ in }
            XCTFail("Queue accepted more than two waiting writes")
        } catch BluetoothOperationError.writeBackpressure {}

        XCTAssertEqual(order, [1])
        link.receiveWrite(from: NSObject(), uuid: writer, error: nil)
        XCTAssertEqual(order, [1])
        link.receiveWrite(from: target, uuid: writer, error: TransportError.deviceUnavailable)
        do {
            try await first.value
            XCTFail("A write with a failed acknowledgement succeeded")
        } catch TransportError.deviceUnavailable {}
        try await second.value
        try await third.value
        XCTAssertEqual(order, [1, 2, 3])
    }

    func testWriteTimeoutClosesLinkAndFailsQueuedWrites() async throws {
        for withResponse in [true, false] {
            let link = try readyLink()
            let queue = link.writeQueue
            let target = try XCTUnwrap(link.characteristic(writer))
            let notifier = try XCTUnwrap(link.characteristic(notify))
            var invalidations = 0
            let first = await launch {
                try await queue.write { id in
                    try await link.sendWrite(id, to: target, withResponse: withResponse, canSend: { false }) {
                        XCTAssertTrue(withResponse, "Write without response bypassed CoreBluetooth backpressure")
                    }
                } invalidate: {
                    invalidations += 1
                    link.startClosing($0)
                }
            }
            let second = await launch {
                try await queue.write { _ in XCTFail("A queued write escaped teardown") } invalidate: { _ in }
            }
            for write in [first, second] {
                do {
                    try await write.value
                    XCTFail("An expired write succeeded")
                } catch BluetoothOperationError.writeTimeout {}
            }
            XCTAssertEqual(invalidations, 1)
            XCTAssertNil(link.inventory)
            link.receiveWrite(from: target, uuid: writer, error: nil)
            link.signalWriteReadiness()
            XCTAssertNil(try link.receiveValue(Data([1]), from: notifier, uuid: notify, notifying: true, error: nil))
        }
    }

    func testWriteWithoutResponseRechecksCapacityOnReadiness() async throws {
        let link = try readyLink()
        let target = try XCTUnwrap(link.characteristic(writer))
        let waiting = expectation(description: "Native capacity checked")
        var canSend = false
        var sent = false
        let write = await launch {
            try await link.writeQueue.write { id in
                try await link.sendWrite(id, to: target, withResponse: false, canSend: {
                    if !canSend { waiting.fulfill() }
                    return canSend
                }) { sent = true }
            } invalidate: { link.startClosing($0) }
        }
        await fulfillment(of: [waiting], timeout: 1)
        XCTAssertFalse(sent)
        canSend = true
        link.signalWriteReadiness()
        try await write.value
        XCTAssertTrue(sent)
    }

    func testCancellingQueuedWritePreservesActiveWriteAndOtherLink() async throws {
        let glasses = try readyLink()
        let ring = try readyLink(role: .ring)
        let target = try XCTUnwrap(glasses.characteristic(writer))
        let issued = expectation(description: "Active G2 write")
        let active = await launch {
            try await glasses.writeQueue.write { id in
                try await glasses.sendWrite(id, to: target, withResponse: true, canSend: { true }) {
                    issued.fulfill()
                }
            } invalidate: { glasses.startClosing($0) }
        }
        await fulfillment(of: [issued], timeout: 1)
        let queued = await launch {
            try await glasses.writeQueue.write { _ in XCTFail("Cancelled queued write reached the peripheral") } invalidate: {
                _ in XCTFail("Cancelling an unsent write tore down G2")
            }
        }
        queued.cancel()
        do {
            try await queued.value
            XCTFail("Cancelled queued write succeeded")
        } catch is CancellationError {}

        var ringSent = false
        let ringTarget = try XCTUnwrap(ring.characteristic(ringWriter))
        try await ring.writeQueue.write { id in
            try await ring.sendWrite(id, to: ringTarget, withResponse: false, canSend: { true }) { ringSent = true }
        } invalidate: { ring.startClosing($0) }
        XCTAssertTrue(ringSent)

        active.cancel()
        do {
            try await active.value
            XCTFail("An active write survived cancellation")
        } catch is CancellationError {}
        glasses.receiveWrite(from: target, uuid: writer, error: nil)
        XCTAssertNil(glasses.inventory)
        XCTAssertNotNil(ring.inventory)
    }

    func testReadTimeoutAndCancellationFenceLateValues() async throws {
        for cancel in [false, true] {
            let link = try readyLink()
            let target = try XCTUnwrap(link.characteristic(writer))
            let issued = expectation(description: "Read sent before teardown")
            let read = Task {
                try await link.read(target, timeout: cancel ? .seconds(5) : .zero) {
                    issued.fulfill()
                } invalidate: { link.startClosing($0) }
            }
            await fulfillment(of: [issued], timeout: 1)
            if cancel { read.cancel() }
            do {
                _ = try await read.value
                XCTFail("Abandoned read succeeded")
            } catch is CancellationError {
                XCTAssertTrue(cancel)
            } catch BluetoothOperationError.readTimeout {
                XCTAssertFalse(cancel)
            }
            XCTAssertNil(link.inventory)
            XCTAssertNil(try link.receiveValue(Data([1]), from: target, uuid: writer, notifying: false, error: nil))
        }
    }

    func testSubscriptionCompletionUsesCurrentCharacteristicAndRequestedState() async throws {
        let link = try readyLink(role: .left)
        let main = try XCTUnwrap(link.characteristic(notify))
        let raw = try XCTUnwrap(link.characteristic(rawNotify))
        let firstIssued = expectation(description: "Main subscription issued")
        let secondIssued = expectation(description: "Raw subscription issued")
        let mainSetup = await launch {
            try await link.subscribe(main, enabled: true, notifying: false) {
                firstIssued.fulfill()
            } invalidate: { link.startClosing($0) }
        }
        let rawSetup = await launch {
            try await link.subscribe(raw, enabled: true, notifying: false) {
                secondIssued.fulfill()
            } invalidate: { link.startClosing($0) }
        }
        await fulfillment(of: [firstIssued, secondIssued], timeout: 1)
        XCTAssertNil(link.receiveSubscription(from: NSObject(), uuid: rawNotify, notifying: true, error: nil))
        XCTAssertNil(link.receiveSubscription(from: main, uuid: notify, notifying: true, error: nil))
        try await mainSetup.value
        try await link.subscribe(main, enabled: true, notifying: true) {
            XCTFail("Repeating an enabled subscription reached the peripheral")
        } invalidate: { _ in XCTFail("An enabled subscription invalidated the link") }
        let failure = link.receiveSubscription(from: raw, uuid: rawNotify, notifying: false, error: nil)
        guard case TransportError.notificationStateMismatch? = failure else { return XCTFail("A required subscription did not fail") }
        do {
            try await rawSetup.value
            XCTFail("Unexpected CCCD state completed subscription")
        } catch TransportError.notificationStateMismatch {}
        link.startClosing(try XCTUnwrap(failure))
        XCTAssertNil(link.receiveSubscription(from: raw, uuid: rawNotify, notifying: true, error: nil))
    }

    func testSubscriptionTimeoutFailsOtherPendingCallbacks() async throws {
        let link = try readyLink()
        let notifier = try XCTUnwrap(link.characteristic(notify))
        let reader = try XCTUnwrap(link.characteristic(writer))
        let readIssued = expectation(description: "Read awaiting reply")
        let read = await launch {
            _ = try await link.read(reader) {
                readIssued.fulfill()
            } invalidate: { link.startClosing($0) }
        }
        await fulfillment(of: [readIssued], timeout: 1)
        do {
            try await link.subscribe(notifier, enabled: true, notifying: false, timeout: .zero) {
            } invalidate: { link.startClosing($0) }
            XCTFail("A subscription succeeded without an acknowledgement")
        } catch BluetoothOperationError.subscriptionTimeout {}
        do {
            try await read.value
            XCTFail("A read survived subscription teardown")
        } catch BluetoothOperationError.subscriptionTimeout {}
        XCTAssertNil(link.receiveSubscription(from: notifier, uuid: notify, notifying: true, error: nil))
        XCTAssertNil(try link.receiveValue(Data([1]), from: reader, uuid: writer, notifying: false, error: nil))
    }

    func testDiscoveryInventoryIsScopedToReadyLinkAndIncludesEmptyServices() throws {
        let link = Link(peripheral: NSObject(), role: .left, firmware: false)
        let main = NSObject(), raw = NSObject(), extra = NSObject()
        XCTAssertTrue(link.didConnect())
        XCTAssertTrue(try link.discover([main, raw, extra]))
        try link.discovered(main, uuid: control.uppercased(), characteristics: [(writer.uppercased(), NSObject()), (notify, NSObject())],
                            maximumUnacknowledgedWrite: 244)
        XCTAssertNil(link.inventory)
        try link.discovered(raw, uuid: rawService, characteristics: [(rawNotify, NSObject())], maximumUnacknowledgedWrite: 244)
        try link.discovered(extra, uuid: "180F", characteristics: [], maximumUnacknowledgedWrite: 244)
        XCTAssertEqual(link.inventory, [control: [writer, notify], rawService: [rawNotify], "0000180f-0000-1000-8000-00805f9b34fb": []])
        XCTAssertFalse(link.invalidatesInventory([NSObject()]))
        XCTAssertTrue(link.invalidatesInventory([main]))
        link.startClosing(TransportError.connectionClosed)
        XCTAssertNil(link.inventory)
        XCTAssertFalse(link.invalidatesInventory([main]))
    }

    func testDiscoveryRejectsMissingMisplacedAndUnsupportedProfileCharacteristics() throws {
        let cases: [(DeviceRole, String, [String], String)] = [
            (.right, "180f", [], writer),
            (.right, "1234", [writer, notify], writer),
            (.right, control, [notify], writer),
            (.right, control, [writer], notify),
            (.right, control, ["5401", notify], writer),
            (.left, control, [writer, notify], rawNotify),
            (.ring, "fe59", [], ringWriter),
            (.ring, ringService, [ringWriter], ringNotify),
        ]
        for (role, uuid, characteristics, expected) in cases {
            let link = Link(peripheral: NSObject(), role: role, firmware: false)
            let service = NSObject()
            XCTAssertTrue(link.didConnect())
            XCTAssertTrue(try link.discover([service]))
            XCTAssertThrowsError(try link.discovered(service, uuid: uuid, characteristics: characteristics.map { ($0, NSObject()) },
                                                     maximumUnacknowledgedWrite: 244)) {
                guard case TransportError.characteristicUnavailable(let missing) = $0 else { return XCTFail("\($0)") }
                XCTAssertEqual(missing, expected)
            }
            XCTAssertNil(link.inventory)
        }
        for unsupported in [Link.ProfileOperation.writeWithoutResponse, .writeBoth, .notify] {
            let role: DeviceRole = unsupported == .writeBoth ? .ring : .right
            let link = Link(peripheral: NSObject(), role: role, firmware: false)
            let service = NSObject()
            XCTAssertTrue(link.didConnect())
            XCTAssertTrue(try link.discover([service]))
            let primary = role == .ring ? ringWriter : writer
            let notifications = role == .ring ? ringNotify : notify
            XCTAssertThrowsError(try link.discovered(service, uuid: role == .ring ? ringService : control,
                                                     characteristics: [(primary, NSObject()), (notifications, NSObject())],
                                                     maximumUnacknowledgedWrite: 244, supports: { _, operation in operation != unsupported })) {
                guard case BluetoothOperationError.unsupportedCharacteristicOperation(let uuid) = $0 else { return XCTFail("\($0)") }
                XCTAssertEqual(uuid, unsupported == .notify ? notifications : primary)
            }
            XCTAssertNil(link.inventory)
        }
    }

    func testDisconnectDeadlineDoesNotReleaseClosingLink() async throws {
        let link = try readyLink()
        do {
            try await link.waitForDisconnect(timeout: .zero) {
                link.startClosing(TransportError.connectionClosed)
            }
            XCTFail("Disconnection completed without a terminal callback")
        } catch BluetoothOperationError.disconnectTimeout {}
        XCTAssertEqual(link.phase, .closing)

        let cancelled = await launch {
            try await link.waitForDisconnect { }
        }
        cancelled.cancel()
        do {
            try await cancelled.value
            XCTFail("Cancelled disconnect waiter succeeded")
        } catch is CancellationError {}
        let current = await launch {
            try await link.waitForDisconnect {
                link.finishDisconnect(nil)
            }
        }
        try await current.value
        XCTAssertEqual(link.phase, .closing)
    }

    func testAdapterWaitSurvivesTransientStatesAndIsolatesCancellation() async throws {
        let waiters = BluetoothAccessWaiters()
        let cancelled = await launch {
            try await waiters.wait(timeout: .seconds(5))
        }
        let other = await launch {
            try await waiters.wait(timeout: .seconds(5))
        }
        waiters.update(state: .unknown, authorization: .notDetermined)
        waiters.update(state: .resetting, authorization: .allowedAlways)
        cancelled.cancel()
        do {
            try await cancelled.value
            XCTFail("Cancelled adapter wait succeeded")
        } catch is CancellationError {}
        waiters.update(state: .poweredOn, authorization: .allowedAlways)
        try await other.value

        let disposed = await launch {
            try await waiters.wait(timeout: .seconds(5))
        }
        waiters.fail(TransportError.connectionClosed)
        waiters.update(state: .poweredOn, authorization: .allowedAlways)
        do {
            try await disposed.value
            XCTFail("A disposed adapter waiter succeeded")
        } catch TransportError.connectionClosed {}
    }

    private func readyLink(role: DeviceRole = .right) throws -> Link {
        let link = Link(peripheral: NSObject(), role: role, firmware: false)
        let primary = NSObject()
        let raw = NSObject()
        XCTAssertTrue(link.didConnect())
        XCTAssertTrue(try link.discover(role == .left ? [primary, raw] : [primary]))
        if role == .left {
            try link.discovered(raw, uuid: rawService, characteristics: [(rawNotify, NSObject())], maximumUnacknowledgedWrite: 244)
        }
        let uuids = role == .ring ? [ringWriter, ringNotify] : [writer, notify]
        try link.discovered(primary, uuid: role == .ring ? ringService : control,
                            characteristics: uuids.map { ($0, NSObject()) }, maximumUnacknowledgedWrite: 244)
        return link
    }

    private func launch(_ operation: @escaping @MainActor () async throws -> Void) async -> Task<Void, Error> {
        let (registration, started) = AsyncStream<Void>.makeStream()
        let task = Task { @MainActor in
            started.yield()
            started.finish()
            try await operation()
        }
        for await _ in registration { break }
        return task
    }
}
#endif
