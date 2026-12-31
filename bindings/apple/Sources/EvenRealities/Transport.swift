import Foundation
import EvenRealitiesCore

/// A device observed by a transport. Bluetooth identifiers are opaque on iOS.
public struct Device: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let role: DeviceRole
    public let rssi: Int?
    /// Transport-provided Bluetooth address, when the OS exposes one.
    public let address: String?

    public init(id: String, name: String, role: DeviceRole, rssi: Int? = nil, address: String? = nil) {
        self.id = id
        self.name = name
        self.role = role
        self.rssi = rssi
        self.address = address
    }
}

public enum DeviceRole: String, Codable, CaseIterable, Sendable {
    case right = "g2_r"
    case left = "g2_l"
    case ring = "r1"

    public var title: String {
        switch self {
        case .right: "G2 Right"
        case .left: "G2 Left"
        case .ring: "R1 Ring"
        }
    }

    public static func classify(_ name: String) -> DeviceRole? {
        EvenRealitiesCore.classifyDevice(name: name).map(DeviceRole.init(coreRole:))
    }
}

public struct GattConnection: Equatable, Sendable {
    public let id: String
    public let role: DeviceRole
    public let mtu: Int

    public init(id: String, role: DeviceRole, mtu: Int) {
        self.id = id
        self.role = role
        self.mtu = mtu
    }
}

public enum TransportEvent: Sendable {
    case device(Device)
    case notification(connectionID: String, characteristic: String, value: Data, deviceTimeMs: Int64?)
    case disconnected(connectionID: String, reason: String, retryable: Bool = false)
}

public enum TransportError: LocalizedError {
    case bluetoothUnavailable(String)
    case deviceUnavailable
    case characteristicUnavailable(String)
    case notificationStateMismatch
    case operationInProgress
    case payloadTooLarge
    case invalidResponse
    case bridge(code: String, message: String)
    case connectionClosed

    public var errorDescription: String? {
        switch self {
        case .bluetoothUnavailable(let detail): detail
        case .deviceUnavailable: "The device is no longer available. Scan again."
        case .characteristicUnavailable(let uuid): "Characteristic \(uuid) is unavailable."
        case .notificationStateMismatch: "The device did not apply the requested notification state."
        case .operationInProgress: "An operation is already in progress."
        case .payloadTooLarge: "The write is larger than the Bluetooth connection permits."
        case .invalidResponse: "The emulator returned an invalid response."
        case .bridge(_, let message): message
        case .connectionClosed: "The connection closed."
        }
    }
}

/// The same GATT operations can be driven by CoreBluetooth or the firmware bridge.
@MainActor
public protocol DeviceTransport: AnyObject {
    var onEvent: ((TransportEvent) -> Void)? { get set }
    func startScan() async throws
    func stopScan() async throws
    func connect(_ device: Device) async throws -> GattConnection
    func disconnect(_ connection: GattConnection) async throws
    func subscribe(_ connection: GattConnection, characteristic: String, enabled: Bool) async throws
    func read(_ connection: GattConnection, characteristic: String) async throws -> Data
    func write(_ connection: GattConnection, characteristic: String, data: Data, withResponse: Bool) async throws
    func close() async
}

/// A transport whose session time advances with the emulated firmware.
@MainActor
public protocol DeviceClockTransport: DeviceTransport {
    func waitForDeviceTime(untilMs: Int64) async throws -> Int64
}

/// Stands in while no connection is chosen or its settings are invalid. The session reports no backend for it.
@MainActor
public protocol UnavailableTransport: DeviceTransport {}

/// A transport that knows whether the app may use Bluetooth.
@MainActor
public protocol BluetoothAccessTransport: DeviceTransport {
    /// nil while the system has not answered yet.
    var bluetoothReady: Bool? { get }
}

/// Service discovery data from the current connection, used by firmware profiles.
@MainActor
public protocol GattDiscoveryTransport: DeviceTransport {
    func hasCharacteristic(_ connection: GattConnection, characteristic: String) throws -> Bool
    func connectFirmware(_ device: Device) async throws -> GattConnection
    /// Whether this connection can carry an R1 firmware update.
    func supportsR1Dfu(_ connection: GattConnection) -> Bool
}

public extension GattDiscoveryTransport {
    func supportsR1Dfu(_ connection: GattConnection) -> Bool { true }
    func connectFirmware(_ device: Device) async throws -> GattConnection { try await connect(device) }
}

/// Optional inventory exposed by a transport after service discovery.
@MainActor
public protocol GattInventoryTransport: DeviceTransport {
    func characteristicInventory(_ connection: GattConnection) throws -> [String: [String]]
}

extension BluetoothTransport: GattInventoryTransport {}

/// Redacts framework/server error strings before crossing the shared session boundary.
func safeTransportFailure(_ error: Error) -> (code: String, message: String) {
    if error is CancellationError { return ("cancelled", "The operation was cancelled.") }
    if let error = error as? BluetoothOperationError {
        switch error {
        case .writeTimeout: return ("write_timeout", "The Bluetooth write timed out.")
        case .readTimeout: return ("read_timeout", "The Bluetooth read timed out.")
        case .subscriptionTimeout: return ("subscription_timeout", "The Bluetooth subscription timed out.")
        case .disconnectTimeout: return ("disconnect_timeout", "Bluetooth did not confirm disconnection.")
        case .writeBackpressure: return ("write_backpressure", "The Bluetooth write queue is full.")
        case .unsupportedCharacteristicOperation: return ("unsupported_operation", "The device does not support this operation.")
        }
    }
    if let error = error as? TransportError {
        switch error {
        case .bluetoothUnavailable: return ("bluetooth_unavailable", "Bluetooth is unavailable. Check the device settings.")
        case .deviceUnavailable: return ("device_unavailable", "The device is unavailable. Scan again.")
        case .characteristicUnavailable: return ("characteristic_not_found", "A required device characteristic is unavailable.")
        case .notificationStateMismatch: return ("notification_state_mismatch", "The device did not apply the notification request.")
        case .operationInProgress: return ("operation_in_progress", "Another operation is in progress.")
        case .payloadTooLarge: return ("payload_too_large", "The write is too large for this connection.")
        case .invalidResponse: return ("invalid_response", "The emulator returned an invalid response.")
        case .connectionClosed: return ("connection_closed", "The connection closed.")
        case .bridge(let code, _):
            switch code.uppercased() {
            case "TIMEOUT": return ("transport_timeout", "The emulator request timed out.")
            case "MTU_FAILED": return ("mtu_failed", "MTU request failed")
            case "SERVICE_NOT_FOUND": return ("service_not_found", "A required device service is unavailable.")
            case "INVALID_MTU": return ("invalid_mtu", "The connection MTU is invalid.")
            default: return ("bridge_error", "The emulator connection failed.")
            }
        }
    }
    return ("transport_error", "The device connection failed.")
}

func safeTransportDisconnect(_ reason: String) -> String {
    switch reason {
    // The session never reopens a link that the other side closed.
    case TransportError.connectionClosed.localizedDescription, "peer_disconnected", "Disconnected": return "connection_closed"
    case BluetoothOperationError.writeTimeout.localizedDescription: return "write_timeout"
    case BluetoothOperationError.readTimeout.localizedDescription: return "read_timeout"
    case BluetoothOperationError.subscriptionTimeout.localizedDescription: return "subscription_timeout"
    case BluetoothOperationError.disconnectTimeout.localizedDescription: return "disconnect_timeout"
    default: return "connection_lost"
    }
}
