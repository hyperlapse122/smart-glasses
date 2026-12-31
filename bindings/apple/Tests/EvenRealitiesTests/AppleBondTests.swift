import EvenRealities
import XCTest

final class AppleBondTests: XCTestCase {
    func testExplicitBondControlIsUnsupportedForUUIDAndMAC() {
        XCTAssertFalse(AppleBond.isSupported)
        for address in ["6F1A2B3C-4D5E-4F60-9A8B-0C1D2E3F4A5B", "AA:BB:CC:DD:EE:03"] {
            let state = AppleBond.bondState(address)
            XCTAssertFalse(state.supported)
            XCTAssertFalse(state.available)
            XCTAssertEqual(state.state.rawValue, "unsupported")
            XCTAssertEqual(state.reason.rawValue, "unsupported_platform")

            let ensure = AppleBond.ensureBond(address)
            XCTAssertEqual(ensure.status, state)
            XCTAssertFalse(ensure.completed)

            let unbond = AppleBond.unbond(address)
            XCTAssertEqual(unbond.status, state)
            XCTAssertFalse(unbond.removed)
        }
    }
}
