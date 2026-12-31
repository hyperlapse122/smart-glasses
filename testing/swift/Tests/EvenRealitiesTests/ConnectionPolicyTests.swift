import XCTest
import EvenRealities

final class ConnectionPolicyTests: XCTestCase {
    func testAddressPairingAndSecureTargetSerialization() throws {
        XCTAssertEqual(parseBridgeAddress(input: "example.local"), "ws://example.local:47811/")
        XCTAssertNil(parseBridgeAddress(input: "https://example.local"))
        XCTAssertEqual(parsePairingCode(input: "abcd-efgh"), "ABCDEFGH")
        XCTAssertNil(parsePairingCode(input: "bad"))
        let target = ConnectionTarget.emulator(url: "ws://example.local:47811/", token: "ABCDEFGH", label: "Local", source: .manual)
        let encoded = try XCTUnwrap(encodeUserTarget(target: target))
        XCTAssertEqual(decodeUserTarget(text: encoded), target)
        XCTAssertFalse(selectConnection(build: nil, persisted: encoded).locked)
        XCTAssertTrue(selectConnection(build: BuildEmulatorOverride(url: nil, token: nil), persisted: encoded).locked)
    }

    func testEnvironmentOverridesNormalizeEmptyValuesAndLockInvalidValues() {
        let absent = selectConnectionFromEnvironment(url: "", token: "", persisted: nil)
        XCTAssertEqual(absent.target, .hardware)
        XCTAssertFalse(absent.locked)
        let invalid = selectConnectionFromEnvironment(url: "not a websocket URL", token: "", persisted: nil)
        XCTAssertTrue(invalid.locked)
        if case .invalid = invalid.target {} else { XCTFail("Invalid build override did not fail closed") }
        let emulator = selectConnectionFromEnvironment(url: "ws://example.local:47811/", token: "ABCDEFGH", persisted: nil)
        XCTAssertTrue(emulator.locked)
        if case .emulator = emulator.target {} else { XCTFail("Valid emulator override was not selected") }
    }

    func testDiscoveryRequiresFirmwareMetadataAndIgnoresLateEvents() throws {
        let run = EmulatorDiscoveryRun()
        XCTAssertEqual(run.start(available: true), "_even-emu._tcp")
        let bad = ResolvedEmulatorService(id: "test", host: "host.local.", port: 47811, txt: [:])
        run.report(event: .found(service: bad)); XCTAssertTrue(run.snapshot().emulators.isEmpty)
        let valid = ResolvedEmulatorService(id: "test", host: "host.local.", port: 47811, txt: ["v":"1", "backend":"renode", "fw":"1"])
        run.report(event: .found(service: valid)); XCTAssertEqual(run.snapshot().emulators.count, 1)
        XCTAssertTrue(run.stop())
        run.report(event: .lost(id: "test")); XCTAssertEqual(run.snapshot().emulators.count, 1)
    }
}
