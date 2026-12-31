#if canImport(CoreBluetooth)
import Foundation
import XCTest
@testable import EvenRealities

final class FirmwareCapabilityTests: XCTestCase {
    @MainActor func testNativeCharacteristicsMustBelongToTheirOtaService() throws {
        let link = BluetoothLink<NSObject, NSObject, NSObject>(peripheral: NSObject(), role: .right, firmware: true)
        let data = NSObject(), control = NSObject()
        let prefix = "00002760-08c2-11e1-9073-0e8ac72e"
        XCTAssertTrue(link.didConnect())
        XCTAssertTrue(try link.discover([data, control]))
        try link.discovered(data, uuid: prefix + "1001", characteristics: [(prefix + "0001", NSObject()), (prefix + "0002", NSObject())], maximumUnacknowledgedWrite: 244)
        try link.discovered(control, uuid: prefix + "5450", characteristics: [(prefix + "5401", NSObject()), (prefix + "5402", NSObject())], maximumUnacknowledgedWrite: 244)
        XCTAssertTrue(link.hasCharacteristic(prefix + "0001", inService: prefix + "1001"))
        XCTAssertTrue(link.hasCharacteristic(prefix + "5402", inService: prefix + "5450"))
        XCTAssertFalse(link.hasCharacteristic(prefix + "0001", inService: prefix + "5450"))
        XCTAssertFalse(link.hasCharacteristic(prefix + "5402", inService: prefix + "1001"))
        XCTAssertFalse(link.hasCharacteristic("5402", inService: prefix + "5450"))
    }
}
#endif
