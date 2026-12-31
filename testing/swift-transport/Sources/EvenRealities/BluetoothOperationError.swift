import Foundation

public enum BluetoothOperationError: LocalizedError {
    case writeBackpressure
    case readTimeout
    case writeTimeout
    case subscriptionTimeout
    case disconnectTimeout
    case unsupportedCharacteristicOperation(String)

    public var errorDescription: String? {
        switch self {
        case .writeBackpressure: "The Bluetooth write queue is full."
        case .readTimeout: "The Bluetooth read timed out."
        case .writeTimeout: "The Bluetooth write timed out."
        case .subscriptionTimeout: "The Bluetooth subscription timed out."
        case .disconnectTimeout: "Bluetooth did not confirm disconnection."
        case .unsupportedCharacteristicOperation(let uuid): "Characteristic \(uuid) does not support this Bluetooth operation."
        }
    }
}
