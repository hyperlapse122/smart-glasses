import XCTest
import EvenRealitiesHostTesting
import EvenRealitiesTesting

final class AsyncFixtureTests: XCTestCase {
    private enum TestFailure: Error { case body }

    func testAsyncScopeClosesAfterThrowingAndExposesStartupMetadata() async throws {
        let cache = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"]
            ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let ring = cache + "/r1/2.5.0.0005"
        let config: [String: JSONValue] = [
            "r1App": .string(ring + "/application.bin"),
            "r1Dat": .string(ring + "/application.dat"),
        ]
        var captured: EmulatorFixture?
        do {
            try await withAsyncEmulator(config: config) { fixture in
                captured = fixture
                let bridge = try fixture.startBridge()
                XCTAssertEqual(bridge.url.port, Int(bridge.port))
                XCTAssertEqual(bridge.bind, "loopback")
                XCTAssertFalse(bridge.pairingCode.isEmpty)
                XCTAssertEqual(bridge.emulator.backend, "renode")
                XCTAssertTrue(bridge.emulator.executesFirmware)
                XCTAssertNil(bridge.emulator.g2LeftMic)
                let initial = try fixture.command("notification_faults", params: [
                    "delay-ms": .number(30), "drop-every": .number(2), "disconnect-after": .number(3)
                ])
                let remote = try await bridge.control.command("notification_fault_log")
                XCTAssertEqual(initial, remote)
                XCTAssertEqual(initial, .object([
                    "notifications": .number(0), "omitted": .number(0), "records": .array([])
                ]))
                XCTAssertThrowsError(try fixture.command("notification_faults", params: ["delay-ms": .number(-1)]))
                guard case .object(let status) = try await bridge.control.command("status") else {
                    return XCTFail("Expected firmware status")
                }
                XCTAssertEqual(status["executes_firmware"], .bool(true))
                throw TestFailure.body
            }
            XCTFail("Expected the callback error")
        } catch TestFailure.body {}
        XCTAssertThrowsError(try XCTUnwrap(captured).command("status"))
    }
}
