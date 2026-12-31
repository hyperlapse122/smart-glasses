import Foundation

/// One native connection attempt. CoreBluetooth's terminal callback releases the
/// peripheral for reuse, even when the caller has already stopped waiting.
@MainActor
final class BluetoothLink<Peripheral, Service: AnyObject, Characteristic: AnyObject> {
    enum Phase: Equatable { case connecting, discoveringServices, discoveringCharacteristics, ready, closing }

    enum ProfileOperation { case writeWithoutResponse, writeBoth, notify }
    private enum Callback: Hashable {
        case read(ObjectIdentifier)
        case subscription(ObjectIdentifier)
    }

    let peripheral: Peripheral
    let id = UUID().uuidString
    let role: DeviceRole
    private let firmware: Bool
    private(set) var phase = Phase.connecting
    private(set) var mtu = 23
    private var services: [ObjectIdentifier: Service] = [:]
    private var undiscoveredServices: Set<ObjectIdentifier> = []
    private var serviceUUIDs: Set<String> = []
    private var characteristics: [String: [String: Characteristic]] = [:]
    var connect: CheckedContinuation<GattConnection, Error>?
    private var disconnect: [UUID: CheckedContinuation<Void, Error>] = [:]
    var reads: [ObjectIdentifier: CheckedContinuation<Data, Error>] = [:]
    private var writes: [ObjectIdentifier: CheckedContinuation<Void, Error>] = [:]
    private var subscriptions: [ObjectIdentifier: (enabled: Bool, continuation: CheckedContinuation<Void, Error>)] = [:]
    private var readyToWrite: (id: UUID, continuation: CheckedContinuation<Void, Error>)?
    private var callbacks: [Callback: UUID] = [:]
    let writeQueue = BluetoothWriteQueue()

    init(peripheral: Peripheral, role: DeviceRole, firmware: Bool) {
        self.peripheral = peripheral
        self.role = role
        self.firmware = firmware
    }

    var connection: GattConnection { GattConnection(id: id, role: role, mtu: mtu) }

    func didConnect() -> Bool {
        guard phase == .connecting else { return false }
        phase = .discoveringServices
        return true
    }

    func discover(_ discovered: [Service]) throws -> Bool {
        guard phase == .discoveringServices else { return false }
        guard !discovered.isEmpty else { throw TransportError.deviceUnavailable }
        services = Dictionary(discovered.map { (ObjectIdentifier($0), $0) }, uniquingKeysWith: { first, _ in first })
        undiscoveredServices = Set(services.keys)
        phase = .discoveringCharacteristics
        return true
    }

    func isDiscovering(_ service: Service) -> Bool {
        phase == .discoveringCharacteristics && undiscoveredServices.contains(ObjectIdentifier(service))
    }

    func discovered(_ service: Service, uuid: String, characteristics discovered: [(String, Characteristic)],
                    maximumUnacknowledgedWrite: Int,
                    supports: (Characteristic, ProfileOperation) -> Bool = { _, _ in true }) throws {
        guard isDiscovering(service) else { return }
        undiscoveredServices.remove(ObjectIdentifier(service))
        let uuid = Self.discoveredUUID(uuid)
        serviceUUIDs.insert(uuid)
        for (characteristic, object) in discovered {
            characteristics[Self.discoveredUUID(characteristic), default: [:]][uuid] = object
        }
        guard undiscoveredServices.isEmpty else { return }
        if !firmware {
            for (service, required) in Self.requiredCharacteristics(for: role) {
                for (uuid, operation) in required {
                    guard let characteristic = characteristics[uuid]?[service] else {
                        throw TransportError.characteristicUnavailable(uuid)
                    }
                    guard supports(characteristic, operation) else {
                        throw BluetoothOperationError.unsupportedCharacteristicOperation(uuid)
                    }
                }
            }
        }
        mtu = max(20, maximumUnacknowledgedWrite) + 3
        phase = .ready
        let pending = connect
        connect = nil
        pending?.resume(returning: connection)
    }

    func characteristic(_ uuid: String) -> Characteristic? {
        guard phase == .ready, UUID(uuidString: uuid) != nil,
              let matches = characteristics[uuid.lowercased()] else { return nil }
        if !firmware, let expected = Self.requiredCharacteristics(for: role).first(where: {
            $0.1.contains { $0.0 == uuid.lowercased() }
        }) {
            return matches[expected.0]
        }
        return matches.count == 1 ? matches.values.first : nil
    }

    func hasCharacteristic(_ uuid: String, inService service: String) -> Bool {
        guard phase == .ready, UUID(uuidString: uuid) != nil, UUID(uuidString: service) != nil else { return false }
        return characteristics[uuid.lowercased()]?[service.lowercased()] != nil
    }

    func invalidatesInventory(_ invalidated: [Service]) -> Bool {
        guard phase == .discoveringCharacteristics || phase == .ready else { return false }
        return invalidated.isEmpty || invalidated.contains { services[ObjectIdentifier($0)] != nil }
    }

    var inventory: [String: [String]]? {
        guard phase == .ready else { return nil }
        var inventory = Dictionary(uniqueKeysWithValues: serviceUUIDs.map { ($0, [String]()) })
        for (uuid, services) in characteristics {
            for service in services.keys { inventory[service, default: []].append(uuid) }
        }
        return inventory.mapValues { $0.sorted() }
    }

    private func requiresSubscription(_ uuid: String) -> Bool {
        !firmware && Self.requiredCharacteristics(for: role).contains { _, requirements in
            requirements.contains { $0.0 == uuid.lowercased() && $0.1 == .notify }
        }
    }

    func accepts(_ object: Characteristic, uuid: String) -> Bool {
        characteristic(uuid) === object
    }

    func receiveValue(_ value: Data?, from object: Characteristic, uuid: String, notifying: Bool,
                      error: Error?) throws -> TransportEvent? {
        guard accepts(object, uuid: uuid) else { return nil }
        let key = ObjectIdentifier(object)
        if let pending = reads.removeValue(forKey: key) {
            callbacks.removeValue(forKey: .read(key))
            if let error { pending.resume(throwing: error) } else { pending.resume(returning: value ?? Data()) }
            return nil
        }
        guard notifying else { return nil }
        if let error { throw error }
        guard let value else { return nil }
        return .notification(connectionID: id, characteristic: uuid.lowercased(), value: value, deviceTimeMs: nil)
    }

    func read(_ target: Characteristic, timeout: Duration = .seconds(2),
              issue: () -> Void, invalidate: @escaping @MainActor (Error) -> Void) async throws -> Data {
        let key = ObjectIdentifier(target)
        guard reads[key] == nil, subscriptions[key] == nil else { throw TransportError.operationInProgress }
        return try await awaitCallback(.read(key), timeout: timeout, error: BluetoothOperationError.readTimeout,
                                       invalidate: invalidate) { continuation in
            reads[key] = continuation
            issue()
        }
    }

    func subscribe(_ target: Characteristic, enabled: Bool, notifying: Bool, timeout: Duration = .seconds(2),
                   issue: () -> Void, invalidate: @escaping @MainActor (Error) -> Void) async throws {
        try Task.checkCancellation()
        let key = ObjectIdentifier(target)
        guard subscriptions[key] == nil, reads[key] == nil else { throw TransportError.operationInProgress }
        guard notifying != enabled else { return }
        try await awaitCallback(.subscription(key), timeout: timeout, error: BluetoothOperationError.subscriptionTimeout,
                                invalidate: invalidate) { continuation in
            subscriptions[key] = (enabled, continuation)
            issue()
        }
    }

    func receiveSubscription(from target: Characteristic, uuid: String, notifying: Bool, error: Error?) -> Error? {
        let key = ObjectIdentifier(target)
        guard accepts(target, uuid: uuid), let pending = subscriptions.removeValue(forKey: key) else { return nil }
        callbacks.removeValue(forKey: .subscription(key))
        let failure = error ?? (notifying == pending.enabled ? nil : TransportError.notificationStateMismatch)
        if let failure {
            pending.continuation.resume(throwing: failure)
            return pending.enabled && requiresSubscription(uuid) ? failure : nil
        }
        pending.continuation.resume()
        return nil
    }

    private func awaitCallback<Value>(_ callback: Callback, timeout: Duration, error: Error,
                                      invalidate: @escaping @MainActor (Error) -> Void,
                                      register: (CheckedContinuation<Value, Error>) -> Void) async throws -> Value {
        try Task.checkCancellation()
        guard phase == .ready else { throw TransportError.connectionClosed }
        let id = UUID()
        let deadline = Task {
            do { try await Task.sleep(for: timeout) } catch { return }
            guard callbacks[callback] == id else { return }
            invalidate(error)
        }
        defer { deadline.cancel() }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                callbacks[callback] = id
                register(continuation)
            }
        } onCancel: {
            Task { @MainActor in
                guard self.callbacks[callback] == id else { return }
                invalidate(CancellationError())
            }
        }
    }

    func validateWrite(count: Int, maximum: Int) throws {
        guard phase == .ready else { throw TransportError.connectionClosed }
        guard count <= min(mtu - 3, maximum) else { throw TransportError.payloadTooLarge }
    }

    func sendWrite(_ id: UUID, to target: Characteristic, withResponse: Bool,
                   canSend: () -> Bool, issue: () throws -> Void) async throws {
        try Task.checkCancellation()
        guard phase == .ready else { throw TransportError.connectionClosed }
        if withResponse {
            let key = ObjectIdentifier(target)
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                writes[key] = continuation
                do { try issue() } catch {
                    writes.removeValue(forKey: key)
                    continuation.resume(throwing: error)
                }
            }
        } else {
            while !canSend() {
                try await withTaskCancellationHandler {
                    try await withCheckedThrowingContinuation { waitForWriteReadiness(id, continuation: $0) }
                } onCancel: {
                    Task { @MainActor in self.cancelWriteReadiness(id) }
                }
                try Task.checkCancellation()
                guard phase == .ready else { throw TransportError.connectionClosed }
            }
            try issue()
        }
    }

    func receiveWrite(from target: Characteristic, uuid: String, error: Error?) {
        guard accepts(target, uuid: uuid),
              let pending = writes.removeValue(forKey: ObjectIdentifier(target)) else { return }
        if let error { pending.resume(throwing: error) } else { pending.resume() }
    }

    func waitForDisconnect(timeout: Duration = .seconds(5), issue: () -> Void) async throws {
        try Task.checkCancellation()
        let id = UUID()
        let deadline = Task {
            do { try await Task.sleep(for: timeout) } catch { return }
            disconnect.removeValue(forKey: id)?.resume(throwing: BluetoothOperationError.disconnectTimeout)
        }
        defer { deadline.cancel() }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                disconnect[id] = continuation
                issue()
            }
        } onCancel: {
            Task { @MainActor in self.disconnect.removeValue(forKey: id)?.resume(throwing: CancellationError()) }
        }
    }

    func finishDisconnect(_ error: Error?) {
        let waiters = disconnect.values
        disconnect.removeAll()
        for waiter in waiters {
            if let error { waiter.resume(throwing: error) } else { waiter.resume() }
        }
    }

    func waitForWriteReadiness(_ id: UUID, continuation: CheckedContinuation<Void, Error>) {
        readyToWrite = (id, continuation)
    }

    func signalWriteReadiness() {
        let pending = readyToWrite
        readyToWrite = nil
        pending?.continuation.resume()
    }

    func cancelWriteReadiness(_ id: UUID) {
        guard let pending = readyToWrite, pending.id == id else { return }
        readyToWrite = nil
        pending.continuation.resume(throwing: CancellationError())
    }

    @discardableResult
    func startClosing(_ error: Error) -> Bool {
        guard phase != .closing else { return false }
        phase = .closing
        connect?.resume(throwing: error)
        connect = nil
        readyToWrite?.continuation.resume(throwing: error)
        readyToWrite = nil
        reads.values.forEach { $0.resume(throwing: error) }
        reads.removeAll()
        writes.values.forEach { $0.resume(throwing: error) }
        writes.removeAll()
        subscriptions.values.forEach { $0.continuation.resume(throwing: error) }
        subscriptions.removeAll()
        callbacks.removeAll()
        writeQueue.close(error)
        undiscoveredServices.removeAll()
        services.removeAll()
        serviceUUIDs.removeAll()
        characteristics.removeAll()
        return true
    }

    static func discoveredUUID(_ uuid: String) -> String {
        let normalized = uuid.lowercased()
        guard normalized.count == 4 || normalized.count == 8 else { return normalized }
        let prefix = normalized.count == 4 ? "0000" : ""
        let expanded = "\(prefix)\(normalized)-0000-1000-8000-00805f9b34fb"
        return UUID(uuidString: expanded) == nil ? normalized : expanded
    }

    private static func requiredCharacteristics(for role: DeviceRole) -> [(String, [(String, ProfileOperation)])] {
        switch role {
        case .ring:
            return [("bae80001-4f05-4503-8e65-3af1f7329d1f", [
                ("bae80012-4f05-4503-8e65-3af1f7329d1f", .writeBoth),
                ("bae80013-4f05-4503-8e65-3af1f7329d1f", .notify),
            ])]
        case .right, .left:
            let control: (String, [(String, ProfileOperation)]) = ("00002760-08c2-11e1-9073-0e8ac72e5450", [
                ("00002760-08c2-11e1-9073-0e8ac72e5401", .writeWithoutResponse),
                ("00002760-08c2-11e1-9073-0e8ac72e5402", .notify),
            ])
            if role == .right { return [control] }
            return [control, ("00002760-08c2-11e1-9073-0e8ac72e6450", [
                ("00002760-08c2-11e1-9073-0e8ac72e6402", .notify),
            ])]
        }
    }
}
