import Foundation
import XCTest
import EvenRealities

final class GoMoreInteropTests: XCTestCase {
    func testSyntheticDemoIsExplicitAndDeterministic() throws {
        let make = { goMoreSyntheticDemoJson(nowSec: 1_700_000_000, seed: "example", frames: [], offsetMinutes: 0, generatedAtMs: 1_700_000_000_000) }
        let first = make()
        XCTAssertEqual(first, make())
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(first.utf8)) as? [String: Any])
        XCTAssertEqual(root["synthetic"] as? Bool, true)
        XCTAssertTrue(first.contains("Synthetic demo"))
    }

    func testSwiftRawStoreRoundTripsAndAnalyzesObservedFrames() throws {
        let frame = GoMoreFrame(epochMs: 1_700_000_000_000, moduleWire: 2, cmdWire: 1, subWire: 2,
                                status: 0, metric: "heartRate", time: "12:00:00", summary: "Observed",
                                values: [GoMoreValue(key: "bpm", value: 77)], hex: "00")
        let store = GoMoreRawStore(initialTsv: "")
        try store.append(frame: frame)
        let raw = try store.rawTsv()
        let restored = GoMoreRawStore(initialTsv: raw)
        let frames = try restored.load(limit: 2000)
        XCTAssertEqual(frames.count, 1)
        XCTAssertEqual(try restored.count(), 1)
        let health = goMoreObservedHealth(nowSec: 1_700_000_000, frames: frames, offsetMinutes: 0, source: "Test")
        XCTAssertEqual(health.latestHr, 77)
        XCTAssertEqual(health.rawApplied, 1)
        let json = try goMoreObservedReadyJson(health: health, generatedAtMs: 1_700_000_000_000)
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
        let latest = try XCTUnwrap(root["latest"] as? [String: Any])
        XCTAssertEqual(latest["heartRateBpm"] as? Int, 77)
        XCTAssertNotNil(try restored.exportText())
        try restored.clear()
        XCTAssertEqual(try restored.count(), 0)
    }
}
