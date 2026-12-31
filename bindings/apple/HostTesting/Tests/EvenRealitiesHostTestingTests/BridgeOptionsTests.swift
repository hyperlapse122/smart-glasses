import Foundation
import XCTest
import EvenRealitiesHostTesting

final class BridgeOptionsTests: XCTestCase {
    func testHostBridgeOptionsAndEvidenceDecodeThroughSwiftFixture() throws {
        let cache = ProcessInfo.processInfo.environment["EVEN_FIRMWARE_CACHE"]
            ?? NSHomeDirectory() + "/.cache/odd-realities/firmware"
        let ring = cache + "/r1/2.5.0.0005"
        try withEmulator(config: [
            "r1App": .string(ring + "/application.bin"),
            "r1Dat": .string(ring + "/application.dat"),
        ]) { fixture in
            let startup = try fixture.startBridge(options: BridgeOptions(clock: .host, eventPageSize: 2))
            XCTAssertEqual(startup.url.host, "127.0.0.1")
            XCTAssertEqual(try fixture.driveClock(untilMs: 25), 0)
            _ = try fixture.command("advance", params: ["ms": .number(25)])
            try fixture.bridgeService()
            XCTAssertEqual(try fixture.driveClock(untilMs: nil), 25)
            XCTAssertTrue(try fixture.bridgeCommands().isEmpty)

            let evidence = try fixture.bridgeEvidence(maxEvents: 1)
            XCTAssertEqual(evidence.url, startup.url)
            XCTAssertEqual(evidence.port, startup.port)
            XCTAssertEqual(evidence.status["backend"], .string("renode"))
            XCTAssertEqual(evidence.events.count, 1)
            XCTAssertTrue(try fixture.bridgeEvidence(since: evidence.lastEventSeq).events.isEmpty)
        }
    }
}
