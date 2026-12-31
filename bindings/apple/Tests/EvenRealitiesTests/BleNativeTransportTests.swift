#if canImport(CoreBluetooth)
import CoreBluetooth
import XCTest
@testable import EvenRealities

final class BleNativeTransportTests: XCTestCase {
    private typealias Link = BluetoothLink<NSObject, NSObject, NSObject>

    private let control = "00002760-08c2-11e1-9073-0e8ac72e5450"
    private let write = "00002760-08c2-11e1-9073-0e8ac72e5401"
    private let notify = "00002760-08c2-11e1-9073-0e8ac72e5402"
    private let raw = "00002760-08c2-11e1-9073-0e8ac72e6402"

    @MainActor
    func testCancellationWhileConnectingOrDiscoveringRejectsLateCallbacks() async throws {
        for discoveryStarted in [false, true] {
            let link = Link(peripheral: NSObject(), role: .right, firmware: false)
            let service = NSObject()
            if discoveryStarted {
                XCTAssertTrue(link.didConnect())
                XCTAssertTrue(try link.discover([service]))
            }

            do {
                let _: GattConnection = try await withCheckedThrowingContinuation { pending in
                    link.connect = pending
                    XCTAssertTrue(link.startClosing(CancellationError()))
                }
                XCTFail("Cancelled connect returned a connection")
            } catch is CancellationError {
                XCTAssertFalse(link.didConnect())
                XCTAssertFalse(try link.discover([service]))
                try link.discovered(service, uuid: control, characteristics: [(write, NSObject()), (notify, NSObject())],
                                    maximumUnacknowledgedWrite: 244)
                XCTAssertNil(link.characteristic(notify))
                XCTAssertFalse(link.startClosing(TransportError.connectionClosed))
            }
        }
    }

    @MainActor
    func testReconnectDiscardsOldServiceAndNotificationObjects() throws {
        let peripheral = NSObject()
        let oldService = NSObject()
        let oldNotify = NSObject()
        let first = try readyLink(peripheral: peripheral, service: oldService, notification: oldNotify)
        first.startClosing(TransportError.connectionClosed)

        let newService = NSObject()
        let newNotify = NSObject()
        let second = Link(peripheral: peripheral, role: .right, firmware: false)
        XCTAssertTrue(second.didConnect())
        XCTAssertTrue(try second.discover([newService]))
        try second.discovered(oldService, uuid: control, characteristics: [(notify, oldNotify)], maximumUnacknowledgedWrite: 244)
        XCTAssertFalse(second.accepts(oldNotify, uuid: notify))
        try second.discovered(newService, uuid: control, characteristics: [(write, NSObject()), (notify, newNotify)],
                              maximumUnacknowledgedWrite: 244)

        let bytes = Data([0xaa, 0x00, 0xff, 0x80])
        XCTAssertNotEqual(first.connection.id, second.connection.id)
        XCTAssertNil(try first.receiveValue(bytes, from: oldNotify, uuid: notify, notifying: true, error: nil))
        XCTAssertNil(try second.receiveValue(bytes, from: oldNotify, uuid: notify, notifying: true, error: nil))
        XCTAssertNil(try second.receiveValue(bytes, from: newNotify, uuid: notify, notifying: false, error: nil))
        XCTAssertNil(try second.receiveValue(nil, from: newNotify, uuid: notify, notifying: true, error: nil))
        guard case let .notification(id, uuid, value, _)? = try second.receiveValue(
            bytes, from: newNotify, uuid: notify.uppercased(), notifying: true, error: nil
        ) else { return XCTFail("The current subscribed characteristic must emit raw bytes") }
        XCTAssertEqual(id, second.connection.id)
        XCTAssertEqual(uuid, notify)
        XCTAssertEqual(value, bytes)
    }

    @MainActor
    func testValueCallbackCompletesPendingReadAndRoutesSubscribedErrors() async throws {
        let notification = NSObject()
        let link = try readyLink(notification: notification)
        let bytes = Data([0xde, 0xad, 0xbe, 0xef])
        let value = try await withCheckedThrowingContinuation { pending in
            link.reads[ObjectIdentifier(notification)] = pending
            XCTAssertNil(try? link.receiveValue(bytes, from: notification, uuid: notify, notifying: true, error: nil))
        }
        XCTAssertEqual(value, bytes)
        XCTAssertThrowsError(try link.receiveValue(nil, from: notification, uuid: notify, notifying: true,
                                                   error: TransportError.connectionClosed)) { error in
            guard case TransportError.connectionClosed = error else { return XCTFail("\(error)") }
        }
    }

    @MainActor
    func testDiscoveryRequiresCharacteristicsOnTheRightServiceAndTracksEachServiceOnce() throws {
        let link = Link(peripheral: NSObject(), role: .left, firmware: false)
        let primary = NSObject()
        let unrelated = NSObject()
        XCTAssertTrue(link.didConnect())
        XCTAssertTrue(try link.discover([primary, unrelated]))
        let writer = NSObject()
        let notifier = NSObject()
        try link.discovered(primary, uuid: control.uppercased(), characteristics: [(write, writer), (notify, notifier)],
                            maximumUnacknowledgedWrite: 244)
        try link.discovered(primary, uuid: control, characteristics: [(notify, NSObject())], maximumUnacknowledgedWrite: 244)
        XCTAssertNil(link.characteristic(notify))
        XCTAssertThrowsError(try link.discovered(unrelated, uuid: "180F", characteristics: [(raw, NSObject())],
                                                 maximumUnacknowledgedWrite: 244)) { error in
            guard case TransportError.characteristicUnavailable(let missing) = error else { return XCTFail("\(error)") }
            XCTAssertEqual(missing, raw)
        }
    }

    @MainActor
    func testRingAppRequiresItsProfileButFirmwareConnectionCanUseAlternateServices() throws {
        let service = NSObject()
        let controlPoint = "8ec90001-f315-4f60-9fb8-838830daea50"
        let characteristic = NSObject()
        for firmware in [false, true] {
            let ring = Link(peripheral: NSObject(), role: .ring, firmware: firmware)
            XCTAssertTrue(ring.didConnect())
            XCTAssertTrue(try ring.discover([service]))
            if firmware {
                try ring.discovered(service, uuid: "FE59", characteristics: [(controlPoint, characteristic)],
                                    maximumUnacknowledgedWrite: 20)
                XCTAssertTrue(ring.characteristic(controlPoint.uppercased()) === characteristic)
            } else {
                XCTAssertThrowsError(try ring.discovered(service, uuid: "FE59", characteristics: [(controlPoint, characteristic)],
                                                         maximumUnacknowledgedWrite: 20)) { error in
                    guard case TransportError.characteristicUnavailable = error else { return XCTFail("\(error)") }
                }
            }
        }
    }

    @MainActor
    func testFullUUIDLookupAndPayloadLimitsUseATTAndModeCapacity() throws {
        let link = try readyLink()
        XCTAssertEqual(link.connection.mtu, 247)
        XCTAssertNotNil(link.characteristic(write.uppercased()))
        XCTAssertNil(link.characteristic("5401"))
        XCTAssertNil(link.characteristic("00002760-08c2-11e1-9073-0e8ac72e5403"))
        XCTAssertNoThrow(try link.validateWrite(count: 244, maximum: 512))
        XCTAssertThrowsError(try link.validateWrite(count: 245, maximum: 512)) { error in
            guard case TransportError.payloadTooLarge = error else { return XCTFail("\(error)") }
        }
        XCTAssertNoThrow(try link.validateWrite(count: 20, maximum: 20))
        XCTAssertThrowsError(try link.validateWrite(count: 21, maximum: 20)) { error in
            guard case TransportError.payloadTooLarge = error else { return XCTFail("\(error)") }
        }
    }

    @MainActor
    func testClosingFailsReadinessAndOlderCancellationLeavesCurrentWaiterAlone() async throws {
        let link = try readyLink()
        let oldWait = UUID()
        let newWait = UUID()
        do {
            try await withCheckedThrowingContinuation { pending in
                link.waitForWriteReadiness(oldWait, continuation: pending)
                link.cancelWriteReadiness(oldWait)
            }
            XCTFail("Cancelled write remained active")
        } catch is CancellationError {}

        try await withCheckedThrowingContinuation { pending in
            link.waitForWriteReadiness(newWait, continuation: pending)
            link.cancelWriteReadiness(oldWait)
            link.signalWriteReadiness()
        }

        do {
            try await withCheckedThrowingContinuation { pending in
                link.waitForWriteReadiness(UUID(), continuation: pending)
                link.startClosing(TransportError.connectionClosed)
                link.signalWriteReadiness()
            }
            XCTFail("A closed link became writable")
        } catch TransportError.connectionClosed {}
    }

    @MainActor
    func testAdapterAndAuthorizationGateScanAndConnect() {
        XCTAssertNoThrow(try BluetoothTransport.requireAccess(state: .poweredOn, authorization: .allowedAlways))
        let denied: [(CBManagerState, CBManagerAuthorization)] = [
            (.poweredOn, .denied), (.poweredOn, .restricted), (.poweredOn, .notDetermined),
            (.unauthorized, .allowedAlways), (.poweredOff, .allowedAlways), (.unknown, .allowedAlways),
            (.unsupported, .allowedAlways), (.resetting, .allowedAlways),
        ]
        for (state, authorization) in denied {
            XCTAssertThrowsError(try BluetoothTransport.requireAccess(state: state, authorization: authorization)) { error in
                guard case TransportError.bluetoothUnavailable = error else { return XCTFail("\(error)") }
            }
        }
    }

    @MainActor
    func testAdapterWaitIgnoresTransientStatesAndCompletesOnReadyOrDenial() async throws {
        let waiters = BluetoothAccessWaiters()
        try await withCheckedThrowingContinuation { pending in
            waiters.register(UUID(), continuation: pending)
            waiters.update(state: .poweredOn, authorization: .allowedAlways)
        }

        do {
            try await withCheckedThrowingContinuation { pending in
                waiters.register(UUID(), continuation: pending)
                waiters.update(state: .unknown, authorization: .notDetermined)
                waiters.update(state: .resetting, authorization: .allowedAlways)
                waiters.update(state: .unauthorized, authorization: .denied)
            }
            XCTFail("Transient states must wait for a settled authorization result")
        } catch TransportError.bluetoothUnavailable {}
    }

    @MainActor
    func testAdapterWaitTimesOutWithoutAnAdapterCallback() async throws {
        let waiters = BluetoothAccessWaiters()
        do {
            try await waiters.wait(timeout: .zero)
            XCTFail("An unresolved adapter wait must time out")
        } catch TransportError.bluetoothUnavailable {}
    }

    @MainActor
    func testAlreadyCancelledAdapterWaitThrowsCancellation() async throws {
        let waiters = BluetoothAccessWaiters()
        let attempt = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            try await waiters.wait(timeout: .zero)
        }
        do {
            try await attempt.value
            XCTFail("A cancelled request entered the adapter wait")
        } catch is CancellationError {}
    }

    @MainActor
    private func readyLink(peripheral: NSObject = NSObject(), service: NSObject = NSObject(),
                           notification: NSObject = NSObject()) throws -> Link {
        let link = Link(peripheral: peripheral, role: .right, firmware: false)
        XCTAssertTrue(link.didConnect())
        XCTAssertTrue(try link.discover([service]))
        try link.discovered(service, uuid: control, characteristics: [(write, NSObject()), (notify, notification)],
                            maximumUnacknowledgedWrite: 244)
        return link
    }
}
#endif
