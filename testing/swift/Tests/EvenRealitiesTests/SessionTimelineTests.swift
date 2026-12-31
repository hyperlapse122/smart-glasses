import Foundation
import XCTest
@testable import EvenRealities

final class SessionTimelineTests: XCTestCase {
    @MainActor func testSleepOffsetUsesEarlierInstantAcrossDaylightSaving() throws {
        let date = try XCTUnwrap(ISO8601DateFormatter().date(from: "2026-03-08T11:00:00Z"))
        let zone = try XCTUnwrap(TimeZone(identifier: "America/New_York"))
        let offsets = EvenRealitiesClient.clockOffsets(at: date, timeZone: zone)
        XCTAssertEqual(offsets.current, -240)
        XCTAssertEqual(offsets.sleep, -300)
    }
}
