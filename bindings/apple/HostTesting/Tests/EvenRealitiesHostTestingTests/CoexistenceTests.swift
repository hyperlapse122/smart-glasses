import XCTest
import EvenRealities
import EvenRealitiesTesting
import EvenRealitiesHostTesting

@MainActor
final class CoexistenceTests: XCTestCase {
    func testHostAndSdkShareARealFirmwareBridge() async throws {
        let fixture = try EmulatorFixture()
        defer { fixture.close() }
        let bridge = try fixture.startBridge()
        let transport = try EmulatorTransport(url: bridge.url, token: bridge.token)
        defer { Task { await transport.close() } }
        var devices: [Device] = []
        transport.onEvent = { event in if case .device(let value) = event { devices.append(value) } }
        try await transport.startScan()
        XCTAssertEqual(Set(devices.map(\.role)), Set([.right, .left, .ring]))
        let right = try XCTUnwrap(devices.first { $0.role == .right })
        try await transport.stopScan()
        let connection = try await transport.connect(right)
        try await transport.subscribe(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e5402", enabled: true)
        let result = try await bridge.control.command("bridge_commands")
        guard case .array(let commands) = result else { return XCTFail("Expected bridge commands") }
        let kinds = commands.compactMap { command -> String? in
            guard case .object(let object) = command, case .string(let kind) = object["type"] else { return nil }
            return kind
        }
        XCTAssertTrue(kinds.contains("connect"))
        XCTAssertTrue(kinds.contains("subscribe"))
        try await transport.disconnect(connection)
        await transport.close()
    }
}
