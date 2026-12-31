#if canImport(CoreBluetooth)
import CoreBluetooth
import Foundation
import EvenRealitiesCore

/// An observation of CoreBluetooth authorization and adapter state.
public enum BluetoothAccessStatus: Equatable {
    case checking, ready, off, denied, restricted, unsupported, resetting
}

@MainActor
protocol BluetoothCentral: AnyObject {
    var state: CBManagerState { get }
    var accessAuthorization: CBManagerAuthorization { get }
    func startUnfilteredScan()
    func stopScan()
    func retrievePeripheral(id: UUID) -> (any BluetoothPeripheral)?
    func connectPeer(_ peripheral: any BluetoothPeripheral)
    func cancelPeer(_ peripheral: any BluetoothPeripheral)
}

@MainActor
protocol BluetoothPeripheral: AnyObject {
    var identifier: UUID { get }
    var state: CBPeripheralState { get }
    var name: String? { get }
    var services: [CBService]? { get }
    var delegate: (any CBPeripheralDelegate)? { get set }
    var canSendWriteWithoutResponse: Bool { get }
    func discoverServices(_ serviceUUIDs: [CBUUID]?)
    func discoverCharacteristics(_ characteristicUUIDs: [CBUUID]?, for service: CBService)
    func setNotifyValue(_ enabled: Bool, for characteristic: CBCharacteristic)
    func isNotifying(_ characteristic: CBCharacteristic) -> Bool
    func readValue(for characteristic: CBCharacteristic)
    func writeValue(_ data: Data, for characteristic: CBCharacteristic, type: CBCharacteristicWriteType)
    func maximumWriteValueLength(for type: CBCharacteristicWriteType) -> Int
}

extension CBCentralManager: BluetoothCentral {
    var accessAuthorization: CBManagerAuthorization { Self.authorization }

    func startUnfilteredScan() { scanForPeripherals(withServices: nil) }

    func retrievePeripheral(id: UUID) -> (any BluetoothPeripheral)? {
        retrievePeripherals(withIdentifiers: [id]).first
    }

    func connectPeer(_ peripheral: any BluetoothPeripheral) {
        if let peripheral = peripheral as? CBPeripheral { connect(peripheral) }
    }

    func cancelPeer(_ peripheral: any BluetoothPeripheral) {
        if let peripheral = peripheral as? CBPeripheral { cancelPeripheralConnection(peripheral) }
    }
}

extension CBPeripheral: BluetoothPeripheral {
    func isNotifying(_ characteristic: CBCharacteristic) -> Bool { characteristic.isNotifying }
}

/// CoreBluetooth owns pairing and publishes opaque peripheral UUIDs on iOS.
@MainActor
public final class BluetoothTransport: NSObject, GattDiscoveryTransport, BluetoothAccessTransport {
    private typealias Link = BluetoothLink<any BluetoothPeripheral, CBService, CBCharacteristic>

    public var onEvent: ((TransportEvent) -> Void)?
    private var central: (any BluetoothCentral)!
    private var closed = false
    private var scan = BluetoothScan()
    private var peripherals: [UUID: any BluetoothPeripheral] = [:]
    private var links: [UUID: Link] = [:]
    private let accessWaiters = BluetoothAccessWaiters()

    public override init() {
        super.init()
        central = CBCentralManager(delegate: self, queue: .main)
    }

    init(central: any BluetoothCentral) {
        super.init()
        self.central = central
    }

    public static func accessStatus(state: CBManagerState, authorization: CBManagerAuthorization) -> BluetoothAccessStatus {
        switch authorization {
        case .denied: return .denied
        case .restricted: return .restricted
        case .notDetermined: return .checking
        case .allowedAlways: break
        @unknown default: return .checking
        }
        switch state {
        case .poweredOn: return .ready
        case .poweredOff: return .off
        case .unauthorized: return .denied
        case .unsupported: return .unsupported
        case .resetting: return .resetting
        case .unknown: return .checking
        @unknown default: return .checking
        }
    }

    public var bluetoothReady: Bool? {
        switch Self.accessStatus(state: central.state, authorization: central.accessAuthorization) {
        case .ready: true
        case .checking, .resetting: nil
        case .off, .denied, .restricted, .unsupported: false
        }
    }

    static func requireAccess(state: CBManagerState, authorization: CBManagerAuthorization) throws {
        let detail: String
        switch accessStatus(state: state, authorization: authorization) {
        case .ready: return
        case .off: detail = "Bluetooth is off. Turn it on in Settings."
        case .denied: detail = "Bluetooth access is denied. Allow access in Settings."
        case .restricted: detail = "Bluetooth access is restricted."
        case .unsupported: detail = "Bluetooth is unavailable on this device."
        case .resetting: detail = "Bluetooth is restarting. Try again."
        case .checking: detail = "Bluetooth is starting. Try again."
        }
        throw TransportError.bluetoothUnavailable(detail)
    }

    public func startScan() async throws {
        let id = try scan.reserve()
        do {
            try await waitForAccess(id: id)
            try Task.checkCancellation()
            try scan.start(id)
            central.startUnfilteredScan()
        } catch {
            if scan.owner == id { scan.stop() }
            throw error
        }
    }

    public func stopScan() async throws { stopScanning() }

    private func stopScanning(error: Error = CancellationError()) {
        if let id = scan.owner { accessWaiters.cancel(id, error: error) }
        let wasRunning = scan.isRunning
        scan.stop()
        if wasRunning, central.state == .poweredOn { central.stopScan() }
    }

    public func connect(_ device: Device) async throws -> GattConnection {
        try await connect(device, firmware: false)
    }

    public func connectFirmware(_ device: Device) async throws -> GattConnection {
        try await connect(device, firmware: true)
    }

    private func connect(_ device: Device, firmware: Bool) async throws -> GattConnection {
        try await waitForAccess()
        guard let uuid = UUID(uuidString: device.id) else { throw TransportError.deviceUnavailable }
        guard links[uuid] == nil else { throw TransportError.operationInProgress }
        guard let peripheral = peripherals[uuid] ?? central.retrievePeripheral(id: uuid) else {
            throw TransportError.deviceUnavailable
        }
        let link = Link(peripheral: peripheral, role: device.role, firmware: firmware)
        links[uuid] = link
        let deadline = Task {
            do { try await Task.sleep(for: .seconds(12)) } catch { return }
            guard link.phase != .ready else { return }
            cancel(link, error: TransportError.deviceUnavailable)
        }
        defer { deadline.cancel() }
        return try await withTaskCancellationHandler {
            let connection = try await withCheckedThrowingContinuation { continuation in
                link.connect = continuation
                peripheral.delegate = self
                central.connectPeer(peripheral)
            }
            try Task.checkCancellation()
            return try readyLink(connection).connection
        } onCancel: {
            Task { @MainActor in self.cancel(link, error: CancellationError()) }
        }
    }

    public func disconnect(_ connection: GattConnection) async throws {
        guard let link = links.values.first(where: { $0.id == connection.id }) else { return }
        try await link.waitForDisconnect {
            cancel(link, error: TransportError.connectionClosed)
        }
    }

    public func hasCharacteristic(_ connection: GattConnection, characteristic: String) throws -> Bool {
        try readyLink(connection).characteristic(characteristic) != nil
    }

    /// Check the exact service and characteristic pair on this connection.
    public func hasCharacteristic(_ connection: GattConnection, characteristic: String, service: String) throws -> Bool {
        try readyLink(connection).hasCharacteristic(characteristic, inService: service)
    }

    /// Discovered service UUIDs and their characteristic UUIDs on an open link.
    public func characteristicInventory(_ connection: GattConnection) throws -> [String: [String]] {
        guard let inventory = try readyLink(connection).inventory else { throw TransportError.connectionClosed }
        return inventory
    }

    public func subscribe(_ connection: GattConnection, characteristic: String, enabled: Bool) async throws {
        let (link, target) = try lookup(connection, characteristic)
        guard Self.supportsNotifications(target) else {
            throw BluetoothOperationError.unsupportedCharacteristicOperation(characteristic)
        }
        try await link.subscribe(target, enabled: enabled, notifying: link.peripheral.isNotifying(target)) {
            link.peripheral.setNotifyValue(enabled, for: target)
        } invalidate: { [weak self] error in
            self?.cancel(link, error: error, reportLoss: true)
        }
    }

    public func read(_ connection: GattConnection, characteristic: String) async throws -> Data {
        let canonical = try validateRawCharacteristic(role: connection.role.coreRole, characteristic: characteristic)
        let (link, target) = try lookup(connection, canonical)
        guard target.properties.contains(.read) else {
            throw BluetoothOperationError.unsupportedCharacteristicOperation(characteristic)
        }
        // Reads and notifications share didUpdateValueFor without a transaction identifier.
        guard !link.peripheral.isNotifying(target) else { throw TransportError.operationInProgress }
        return try await link.read(target) {
            link.peripheral.readValue(for: target)
        } invalidate: { [weak self] error in
            self?.cancel(link, error: error, reportLoss: true)
        }
    }

    public func write(_ connection: GattConnection, characteristic: String, data: Data, withResponse: Bool) async throws {
        try Task.checkCancellation()
        let (link, target) = try lookup(connection, characteristic)
        let peripheral = link.peripheral
        let mode: CBCharacteristicWriteType = withResponse ? .withResponse : .withoutResponse
        guard target.properties.contains(withResponse ? .write : .writeWithoutResponse) else {
            throw BluetoothOperationError.unsupportedCharacteristicOperation(characteristic)
        }
        try link.validateWrite(count: data.count, maximum: peripheral.maximumWriteValueLength(for: mode))
        try await link.writeQueue.write { [weak self] id in
            try await link.sendWrite(id, to: target, withResponse: withResponse,
                                     canSend: { peripheral.canSendWriteWithoutResponse }) {
                guard let self else { throw TransportError.connectionClosed }
                _ = try self.readyLink(connection)
                try link.validateWrite(count: data.count, maximum: peripheral.maximumWriteValueLength(for: mode))
                peripheral.writeValue(data, for: target, type: mode)
            }
        } invalidate: { [weak self] error in
            self?.cancel(link, error: error, reportLoss: true)
        }
    }

    private static func supportsNotifications(_ characteristic: CBCharacteristic) -> Bool {
        !characteristic.properties.intersection([.notify, .indicate, .notifyEncryptionRequired, .indicateEncryptionRequired]).isEmpty
    }

    public func close() async {
        guard !closed else { return }
        closed = true
        stopScanning(error: TransportError.connectionClosed)
        accessWaiters.fail(TransportError.connectionClosed)
        for (uuid, link) in Array(links) {
            cancel(link, error: TransportError.connectionClosed)
            finish(uuid, link: link, error: TransportError.connectionClosed)
        }
        peripherals.removeAll()
    }

    private func waitForAccess(id: UUID = UUID()) async throws {
        try Task.checkCancellation()
        guard !closed else { throw TransportError.connectionClosed }
        let status = Self.accessStatus(state: central.state, authorization: central.accessAuthorization)
        if status == .checking || status == .resetting {
            try await accessWaiters.wait(timeout: .seconds(10), id: id)
            try Task.checkCancellation()
            guard !closed else { throw TransportError.connectionClosed }
        }
        try Self.requireAccess(state: central.state, authorization: central.accessAuthorization)
    }

    private func readyLink(_ connection: GattConnection) throws -> Link {
        guard let link = links.values.first(where: { $0.id == connection.id }), link.phase == .ready,
              link.role == connection.role, link.peripheral.state == .connected else {
            throw TransportError.connectionClosed
        }
        return link
    }

    private func lookup(_ connection: GattConnection, _ uuid: String) throws -> (Link, CBCharacteristic) {
        let link = try readyLink(connection)
        guard let characteristic = link.characteristic(uuid) else { throw TransportError.characteristicUnavailable(uuid) }
        return (link, characteristic)
    }

    private func currentLink(_ peripheral: any BluetoothPeripheral) -> Link? {
        guard let link = links[peripheral.identifier], link.peripheral === peripheral else { return nil }
        return link
    }

    private func connectedLink(_ peripheral: any BluetoothPeripheral) -> Link? {
        guard peripheral.state == .connected else { return nil }
        return currentLink(peripheral)
    }

    private func cancel(_ link: Link, error: Error, reportLoss: Bool = false) {
        guard currentLink(link.peripheral) === link else { return }
        let wasReady = link.phase == .ready
        guard link.startClosing(error) else { return }
        central.cancelPeer(link.peripheral)
        if wasReady, reportLoss {
            let retryable: Bool
            switch error {
            case BluetoothOperationError.readTimeout, BluetoothOperationError.writeTimeout,
                 BluetoothOperationError.subscriptionTimeout:
                retryable = true
            default:
                retryable = false
            }
            onEvent?(.disconnected(connectionID: link.id, reason: error.localizedDescription, retryable: retryable))
        }
    }

    private func finish(_ uuid: UUID, link: Link, error: Error?) {
        guard currentLink(link.peripheral) === link else { return }
        let wasReady = link.phase == .ready
        links.removeValue(forKey: uuid)
        link.peripheral.delegate = nil
        link.startClosing(error ?? TransportError.connectionClosed)
        link.finishDisconnect(error)
        if wasReady {
            onEvent?(.disconnected(connectionID: link.id, reason: error?.localizedDescription ?? "Disconnected"))
        }
    }

    func adapterDidUpdate(state: CBManagerState, authorization: CBManagerAuthorization) {
        guard !closed else { return }
        accessWaiters.update(state: state, authorization: authorization)
        do {
            try Self.requireAccess(state: state, authorization: authorization)
        } catch {
            if scan.isRunning { stopScanning(error: error) }
            peripherals.removeAll()
            for (uuid, link) in Array(links) { finish(uuid, link: link, error: error) }
        }
    }

    func didDiscoverPeer(_ peripheral: any BluetoothPeripheral, advertisedName: String?, rssi: Int) {
        let name = advertisedName ?? peripheral.name ?? ""
        guard let device = scan.discover(id: peripheral.identifier, name: name, rssi: rssi) else { return }
        peripherals[peripheral.identifier] = peripheral
        onEvent?(.device(device))
    }

    func didConnectPeer(_ peripheral: any BluetoothPeripheral) {
        guard peripheral.state == .connected, currentLink(peripheral)?.didConnect() == true else { return }
        peripheral.discoverServices(nil)
    }

    func didFailToConnectPeer(_ peripheral: any BluetoothPeripheral, error: Error?) {
        guard peripheral.state == .disconnected, let link = currentLink(peripheral),
              link.phase == .connecting || link.phase == .closing else { return }
        finish(peripheral.identifier, link: link, error: error)
    }

    func didDisconnectPeer(_ peripheral: any BluetoothPeripheral, error: Error?) {
        // The terminal callback releases the peripheral for a new attempt.
        guard peripheral.state == .disconnected, let link = currentLink(peripheral) else { return }
        finish(peripheral.identifier, link: link, error: error)
    }
}

extension BluetoothTransport: @preconcurrency CBCentralManagerDelegate {
    public func centralManagerDidUpdateState(_ central: CBCentralManager) {
        adapterDidUpdate(state: central.state, authorization: central.accessAuthorization)
    }

    public func centralManager(_ central: CBCentralManager, didDiscover peripheral: CBPeripheral,
                               advertisementData: [String: Any], rssi RSSI: NSNumber) {
        didDiscoverPeer(peripheral, advertisedName: advertisementData[CBAdvertisementDataLocalNameKey] as? String,
                        rssi: RSSI.intValue)
    }

    public func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        didConnectPeer(peripheral)
    }

    public func centralManager(_ central: CBCentralManager, didFailToConnect peripheral: CBPeripheral, error: Error?) {
        didFailToConnectPeer(peripheral, error: error)
    }

    public func centralManager(_ central: CBCentralManager, didDisconnectPeripheral peripheral: CBPeripheral, error: Error?) {
        didDisconnectPeer(peripheral, error: error)
    }
}

@MainActor
final class BluetoothAccessWaiters {
    private var pending: [UUID: CheckedContinuation<Void, Error>] = [:]

    func wait(timeout: Duration, id: UUID = UUID()) async throws {
        try Task.checkCancellation()
        let deadline = Task {
            do { try await Task.sleep(for: timeout) } catch { return }
            pending.removeValue(forKey: id)?.resume(throwing: TransportError.bluetoothUnavailable(
                "Bluetooth did not become ready. Try again."
            ))
        }
        defer { deadline.cancel() }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { register(id, continuation: $0) }
        } onCancel: {
            Task { @MainActor in self.cancel(id, error: CancellationError()) }
        }
        try Task.checkCancellation()
    }

    func cancel(_ id: UUID, error: Error) {
        pending.removeValue(forKey: id)?.resume(throwing: error)
    }

    func register(_ id: UUID, continuation: CheckedContinuation<Void, Error>) {
        pending[id] = continuation
    }

    func update(state: CBManagerState, authorization: CBManagerAuthorization) {
        let status = BluetoothTransport.accessStatus(state: state, authorization: authorization)
        guard status != .checking, status != .resetting else { return }
        do {
            try BluetoothTransport.requireAccess(state: state, authorization: authorization)
            drain(.success(()))
        } catch {
            fail(error)
        }
    }

    func fail(_ error: Error) { drain(.failure(error)) }

    private func drain(_ result: Result<Void, Error>) {
        let waiters = pending.values
        pending.removeAll()
        for waiter in waiters { waiter.resume(with: result) }
    }
}

extension BluetoothTransport {
    func didBecomeWritable(_ peripheral: any BluetoothPeripheral) {
        guard let link = connectedLink(peripheral), link.phase == .ready else { return }
        link.signalWriteReadiness()
    }

    func didDiscoverServices(_ peripheral: any BluetoothPeripheral, error: Error?) {
        guard let link = connectedLink(peripheral), link.phase == .discoveringServices else { return }
        do {
            if let error { throw error }
            let services = peripheral.services ?? []
            if try link.discover(services) {
                for service in services { peripheral.discoverCharacteristics(nil, for: service) }
            }
        } catch { cancel(link, error: error) }
    }

    func didDiscoverCharacteristics(_ peripheral: any BluetoothPeripheral, service: CBService, error: Error?) {
        guard let link = connectedLink(peripheral), link.isDiscovering(service) else { return }
        do {
            if let error { throw error }
            try link.discovered(service, uuid: service.uuid.uuidString,
                                characteristics: (service.characteristics ?? []).map { ($0.uuid.uuidString, $0) },
                                maximumUnacknowledgedWrite: peripheral.maximumWriteValueLength(for: .withoutResponse)) {
                characteristic, operation in
                switch operation {
                case .writeWithoutResponse: characteristic.properties.contains(.writeWithoutResponse)
                case .writeBoth: characteristic.properties.isSuperset(of: [.write, .writeWithoutResponse])
                case .notify: Self.supportsNotifications(characteristic)
                }
            }
        } catch { cancel(link, error: error) }
    }

    func didUpdateValue(_ peripheral: any BluetoothPeripheral, characteristic: CBCharacteristic, value: Data?, error: Error?) {
        guard let link = connectedLink(peripheral) else { return }
        do {
            if let event = try link.receiveValue(value, from: characteristic, uuid: Link.discoveredUUID(characteristic.uuid.uuidString),
                                                 notifying: peripheral.isNotifying(characteristic), error: error) {
                onEvent?(event)
            }
        } catch {
            cancel(link, error: error, reportLoss: true)
        }
    }

    func didWriteValue(_ peripheral: any BluetoothPeripheral, characteristic: CBCharacteristic, error: Error?) {
        connectedLink(peripheral)?.receiveWrite(from: characteristic,
                                             uuid: Link.discoveredUUID(characteristic.uuid.uuidString), error: error)
    }

    func didUpdateNotificationState(_ peripheral: any BluetoothPeripheral, characteristic: CBCharacteristic, error: Error?) {
        guard let link = connectedLink(peripheral),
              let failure = link.receiveSubscription(from: characteristic, uuid: Link.discoveredUUID(characteristic.uuid.uuidString),
                                                     notifying: peripheral.isNotifying(characteristic), error: error) else { return }
        cancel(link, error: failure, reportLoss: true)
    }

    func didInvalidateServices(_ peripheral: any BluetoothPeripheral, services invalidatedServices: [CBService]) {
        guard let link = connectedLink(peripheral), link.invalidatesInventory(invalidatedServices) else { return }
        // Reconnecting gives the caller a fresh inventory and subscription state.
        cancel(link, error: TransportError.connectionClosed, reportLoss: true)
    }
}

extension BluetoothTransport: @preconcurrency CBPeripheralDelegate {
    public func peripheralIsReady(toSendWriteWithoutResponse peripheral: CBPeripheral) {
        didBecomeWritable(peripheral)
    }

    public func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: Error?) {
        didDiscoverServices(peripheral, error: error)
    }

    public func peripheral(_ peripheral: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        didDiscoverCharacteristics(peripheral, service: service, error: error)
    }

    public func peripheral(_ peripheral: CBPeripheral, didUpdateValueFor characteristic: CBCharacteristic, error: Error?) {
        didUpdateValue(peripheral, characteristic: characteristic, value: characteristic.value, error: error)
    }

    public func peripheral(_ peripheral: CBPeripheral, didWriteValueFor characteristic: CBCharacteristic, error: Error?) {
        didWriteValue(peripheral, characteristic: characteristic, error: error)
    }

    public func peripheral(_ peripheral: CBPeripheral, didUpdateNotificationStateFor characteristic: CBCharacteristic, error: Error?) {
        didUpdateNotificationState(peripheral, characteristic: characteristic, error: error)
    }

    public func peripheral(_ peripheral: CBPeripheral, didModifyServices invalidatedServices: [CBService]) {
        didInvalidateServices(peripheral, services: invalidatedServices)
    }
}
#endif
