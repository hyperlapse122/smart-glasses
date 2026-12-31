#if canImport(CoreBluetooth)
import CoreBluetooth
import XCTest
import EvenRealities

final class BluetoothAccessTests: XCTestCase {
    @MainActor
    func testAuthorizationAndAdapterAreBothRequired() {
        XCTAssertEqual(BluetoothTransport.accessStatus(state: .poweredOn, authorization: .allowedAlways), .ready)
        XCTAssertEqual(BluetoothTransport.accessStatus(state: .poweredOff, authorization: .allowedAlways), .off)
        XCTAssertEqual(BluetoothTransport.accessStatus(state: .poweredOn, authorization: .denied), .denied)
        XCTAssertEqual(BluetoothTransport.accessStatus(state: .poweredOn, authorization: .restricted), .restricted)
        XCTAssertEqual(BluetoothTransport.accessStatus(state: .poweredOn, authorization: .notDetermined), .checking)
    }
}
#endif
