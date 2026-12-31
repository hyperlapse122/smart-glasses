import Foundation

struct BluetoothScan {
    private(set) var owner: UUID?
    private(set) var isRunning = false
    private var seen: Set<UUID> = []

    mutating func reserve() throws -> UUID {
        guard owner == nil else { throw TransportError.operationInProgress }
        let id = UUID()
        owner = id
        return id
    }

    mutating func start(_ id: UUID) throws {
        guard owner == id else { throw CancellationError() }
        isRunning = true
    }

    mutating func stop() {
        owner = nil
        isRunning = false
        seen.removeAll()
    }

    mutating func discover(id: UUID, name: String, rssi: Int) -> Device? {
        guard isRunning, let role = DeviceRole.classify(name), seen.insert(id).inserted else { return nil }
        return Device(id: id.uuidString, name: name, role: role, rssi: rssi)
    }
}
