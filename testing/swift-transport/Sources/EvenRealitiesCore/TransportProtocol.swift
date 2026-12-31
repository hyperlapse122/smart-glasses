import CTransportProtocol
import Foundation

public enum DeviceRole: UInt8 {
    case g2Right = 1
    case g2Left = 2
    case r1 = 3
}

public enum SdkError: Error {
    // Match the spelling of the upstream Swift binding.
    case InvalidInput(detail: String)
}

public func classifyDevice(name: String) -> DeviceRole? {
    Array(name.utf8).withUnsafeBufferPointer { bytes in
        DeviceRole(rawValue: swift_transport_classify(bytes.baseAddress, bytes.count))
    }
}

public func isValidGattServerMessage(text: String) -> Bool {
    Array(text.utf8).withUnsafeBufferPointer { bytes in
        swift_transport_validate_message(bytes.baseAddress, bytes.count)
    }
}

public func validateG2OtaBlock(data: Data, mtu: UInt16) -> Bool {
    data.withUnsafeBytes { bytes in
        swift_transport_validate_ota_block(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, mtu)
    }
}

public func validateRawCharacteristic(role: DeviceRole, characteristic: String) throws -> String {
    var canonical = [UInt8](repeating: 0, count: 36)
    let length = canonical.withUnsafeMutableBufferPointer { output in
        Array(characteristic.utf8).withUnsafeBufferPointer { bytes in
            swift_transport_resolve_characteristic(
                role.rawValue, bytes.baseAddress, bytes.count, output.baseAddress, output.count
            )
        }
    }
    guard length > 0 else { throw SdkError.InvalidInput(detail: "unknown_characteristic") }
    return String(decoding: canonical.prefix(length), as: UTF8.self)
}
