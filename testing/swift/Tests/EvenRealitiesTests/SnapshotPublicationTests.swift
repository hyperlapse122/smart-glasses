import Combine
import XCTest
@testable import EvenRealities

final class SnapshotPublicationTests: XCTestCase {
    @MainActor
    func testConsumersSeeNewSnapshotsUntilTheyCancel() async throws {
        let transport = ScanOnlyTransport()
        let client = EvenRealitiesClient(transport: transport)
        let initial = client.snapshot
        XCTAssertFalse(initial.scanning)
        var seen: [SessionSnapshot] = []
        let subscription = client.$snapshot.sink { seen.append($0) }
        XCTAssertEqual(seen, [initial])

        client.startScan()
        XCTAssertTrue(client.snapshot.scanning)
        XCTAssertEqual(seen, [initial, client.snapshot], "One publication, before the call returns")
        transport.onEvent?(.device(Device(id: "left", name: "Even G2_S21_L_0201", role: .left, rssi: -40)))
        XCTAssertEqual(client.snapshot.devices.count, 1)
        let found = seen.count
        transport.onEvent?(.device(Device(id: "left", name: "Even G2_S21_L_0201", role: .left, rssi: -40)))
        XCTAssertEqual(seen.count, found, "An equal snapshot is not a change")
        XCTAssertFalse(initial.scanning, "A held snapshot does not change")
        XCTAssertTrue(initial.devices.isEmpty)

        subscription.cancel()
        client.stopScan()
        XCTAssertFalse(client.snapshot.scanning)
        XCTAssertEqual(seen.count, found)
        await client.close()
    }
}

@MainActor
private final class ScanOnlyTransport: DeviceTransport {
    var onEvent: ((TransportEvent) -> Void)?
    func startScan() async throws {}
    func stopScan() async throws {}
    func connect(_ device: Device) async throws -> GattConnection { throw TransportError.connectionClosed }
    func disconnect(_ connection: GattConnection) async throws {}
    func subscribe(_ connection: GattConnection, characteristic: String, enabled: Bool) async throws {}
    func read(_ connection: GattConnection, characteristic: String) async throws -> Data { Data() }
    func write(_ connection: GattConnection, characteristic: String, data: Data, withResponse: Bool) async throws {}
    func close() async {}
}
