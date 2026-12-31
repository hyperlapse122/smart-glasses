import Foundation
import CoreFoundation
import EvenRealitiesCore

@MainActor
protocol BridgeSocket: AnyObject {
    /// `.invalid` until a close frame arrives.
    var closeCode: URLSessionWebSocketTask.CloseCode { get }
    func resume()
    func send(_ message: URLSessionWebSocketTask.Message) async throws
    func receive() async throws -> URLSessionWebSocketTask.Message
    func cancel(with closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?)
}

extension URLSessionWebSocketTask: BridgeSocket {}

/// Non-sensitive diagnostics emitted by the emulator bridge client.
public struct GattDiagnostic: Equatable, Sendable {
    public let kind: String
    public let message: String
    public let peer: String?
    public let generation: UInt64?
}

/// Bridge-level capabilities; firmware service availability is learned from G2 discovery.
public struct EmulatorCapabilities: Equatable, Sendable {
    public let backend: String
    public let executesFirmware: Bool
    public let bondControl: Bool
    public let modeledRingBinding: Bool
    public let macAddress: Bool
    public let g2LeftMic: Bool
    public let g2Ota: Bool
    public let r1Dfu: Bool

    public init(backend: String, executesFirmware: Bool, bondControl: Bool, modeledRingBinding: Bool,
                macAddress: Bool, g2LeftMic: Bool, g2Ota: Bool, r1Dfu: Bool) {
        self.backend = backend
        self.executesFirmware = executesFirmware
        self.bondControl = bondControl
        self.modeledRingBinding = modeledRingBinding
        self.macAddress = macAddress
        self.g2LeftMic = g2LeftMic
        self.g2Ota = g2Ota
        self.r1Dfu = r1Dfu
    }
}

/// Connects to the host's firmware-backed raw-GATT WebSocket bridge.
@MainActor
public final class EmulatorTransport: DeviceClockTransport, GattDiscoveryTransport, GattInventoryTransport, BluetoothAccessTransport {
    public var onEvent: ((TransportEvent) -> Void)?
    /// Count of malformed server messages discarded by the bridge boundary.
    public private(set) var malformedMessageCount = 0
    public private(set) var diagnostics: [GattDiagnostic] = []
    private(set) var timedOutCommand: String?
    private let socketFactory: (URLRequest) -> any BridgeSocket
    private let timeoutNanoseconds: UInt64
    private let firmwareTimeoutNanoseconds: UInt64
    private let firmwareEndTimeoutNanoseconds: UInt64
    private let configuration: URLRequest
    /// The pairing code. The session keeps it out of everything it publishes.
    let token: String
    private var socket: any BridgeSocket
    private var socketGeneration: UInt64 = 0
    private var reader: Task<Void, Never>?
    private var pending: [String: CheckedContinuation<[String: Any], Error>] = [:]
    private var pendingConnections: [String: (connectionID: String, type: String)] = [:]
    private var pendingCommands: [String: String] = [:]
    private var timeouts: [String: Task<Void, Never>] = [:]
    private var connections: [String: Int] = [:]
    private var replacedConnectionIDs: [String] = []
    private var connectionCharacteristics: [String: Set<String>] = [:]
    private var connectionInventory: [String: [String: [String]]] = [:]
    private var notificationServices: [String: [String: String]] = [:]
    private var connectionPeers: [String: (role: DeviceRole, generation: UInt32)] = [:]
    private var connectionOta: [String: (supported: Bool, batch: Bool)] = [:]
    public private(set) var verifiedFirmwareMetadata = false
    private var modeledRingBindingSupported = false
    public private(set) var g2LeftMicrophone = false
    private var discoveredG2Ota = false
    public var capabilities: EmulatorCapabilities {
        EmulatorCapabilities(backend: "renode", executesFirmware: true, bondControl: false,
                             modeledRingBinding: modeledRingBindingSupported, macAddress: true, g2LeftMic: g2LeftMicrophone,
                             g2Ota: discoveredG2Ota, r1Dfu: true)
    }
    private var notificationSequence: [String: UInt64] = [:]
    private var lastWrite: Task<Void, Error>?
    private var queuedWrites = 0
    private let maxQueuedWrites = 64
    private var nextID = 0
    private var closed = false
    private var permanentlyClosed = false

    public convenience init(url: URL, token: String, session: URLSession = .shared) throws {
        try self.init(url: url, token: token, timeoutNanoseconds: 30_000_000_000) { session.webSocketTask(with: $0) }
    }

    init(url: URL, token: String, timeoutNanoseconds: UInt64, firmwareTimeoutNanoseconds: UInt64 = 120_000_000_000,
         firmwareEndTimeoutNanoseconds: UInt64 = 300_000_000_000, socketFactory: @escaping (URLRequest) -> any BridgeSocket) throws {
        guard ["ws", "wss"].contains(url.scheme?.lowercased() ?? ""), !token.isEmpty else {
            throw TransportError.invalidResponse
        }
        var request = URLRequest(url: url)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        configuration = request
        self.token = token
        self.socketFactory = socketFactory
        self.timeoutNanoseconds = timeoutNanoseconds
        self.firmwareTimeoutNanoseconds = firmwareTimeoutNanoseconds
        self.firmwareEndTimeoutNanoseconds = firmwareEndTimeoutNanoseconds
        socket = socketFactory(request)
        socket.resume()
        let current = socket
        reader = Task { [weak self] in await self?.receiveLoop(current, generation: 0) }
    }

    public func startScan() async throws {
        try reconnectIfNeeded()
        let result = try await request("scan_start")
        guard Self.boolean(result["scanning"]) == true, let advertisements = result["advertisements"] as? [[String: Any]], advertisements.allSatisfy(Self.validAdvertisement) else { throw invalidServerResponse() }
        for advertisement in advertisements {
            handleEvent("advertisement", ["advertisement": advertisement])
        }
    }
    public func stopScan() async throws {
        let result = try await request("scan_stop")
        guard Self.boolean(result["scanning"]) == false else { throw invalidServerResponse() }
    }

    public func waitForDeviceTime(untilMs: Int64) async throws -> Int64 {
        // Firmware bridge operations can hold the server while Renode commits a
        // batch. Timing out the shared clock request would close every peer.
        let result = try await request("wait_clock", fields: ["untilMs": untilMs], timeout: max(timeoutNanoseconds, firmwareEndTimeoutNanoseconds))
        guard let time = Self.unsignedInteger(result["timeMs"]) else { throw invalidServerResponse() }
        return Int64(time)
    }

    public func connect(_ device: Device) async throws -> GattConnection {
        try await connect(device, firmwareProfile: false)
    }

    public func connectFirmware(_ device: Device) async throws -> GattConnection {
        try await connect(device, firmwareProfile: true)
    }

    private func connect(_ device: Device, firmwareProfile: Bool) async throws -> GattConnection {
        try reconnectIfNeeded()
        let value = try await request("connect", fields: ["peer": device.role.rawValue], timeout: max(timeoutNanoseconds, 120_000_000_000))
        guard let id = value["connectionId"] as? String,
              let peer = value["peer"] as? String, peer == device.role.rawValue,
              let parsed = Self.parseConnectionID(id), parsed.role == device.role,
              let generation = Self.unsignedInteger(value["generation"]), generation == UInt64(parsed.generation),
              let initialMTU = Self.unsignedInteger(value["mtu"]), (23...517).contains(initialMTU),
              let name = value["name"] as? String, !name.isEmpty,
              let address = value["address"] as? String, Self.validAddress(address),
              let services = value["services"] as? [[String: Any]],
              let firmware = value["emulator"] as? [String: Any],
              firmware["backend"] as? String == "renode",
              Self.boolean(firmware["executesFirmware"]) == true else {
            endConnection(TransportError.invalidResponse, generation: socketGeneration)
            throw TransportError.invalidResponse
        }
        verifiedFirmwareMetadata = true
        modeledRingBindingSupported = Self.boolean(firmware["modeledRingBinding"]) ?? false
        var characteristics: Set<String> = []
        var notifiable: [String: String] = [:]
        var otaCharacteristics: [String: Set<String>] = [:]
        var ringService = false
        if let value = firmware["g2LeftMic"] {
            guard let supported = Self.boolean(value) else { throw invalidServerResponse() }
            g2LeftMicrophone = supported
        } else { g2LeftMicrophone = false }
        for service in services {
            guard let serviceID = service["uuid"] as? String, UUID(uuidString: serviceID) != nil,
                  let entries = service["characteristics"] as? [[String: Any]] else {
                endConnection(TransportError.invalidResponse, generation: socketGeneration)
                throw TransportError.invalidResponse
            }
            if serviceID.lowercased() == "bae80001-4f05-4503-8e65-3af1f7329d1f" { ringService = true }
            for entry in entries {
                guard let uuid = entry["uuid"] as? String, UUID(uuidString: uuid) != nil,
                      let properties = entry["properties"] as? [String], properties.allSatisfy({ ["read", "write", "writeWithoutResponse", "notify", "indicate"].contains($0) }) else {
                    endConnection(TransportError.invalidResponse, generation: socketGeneration)
                    throw TransportError.invalidResponse
                }
                characteristics.insert(uuid.lowercased())
                otaCharacteristics[serviceID.lowercased(), default: []].insert(uuid.lowercased())
                if properties.contains("notify") || properties.contains("indicate") { notifiable[uuid.lowercased()] = serviceID.lowercased() }
            }
        }
        if device.role == .ring && !firmwareProfile && !ringService {
            _ = try? await request("disconnect", fields: ["connectionId": id])
            throw TransportError.bridge(code: "SERVICE_NOT_FOUND", message: "The R1 main service was not found.")
        }
        connections[id] = Int(initialMTU)
        connectionCharacteristics[id] = characteristics
        connectionInventory[id] = otaCharacteristics.mapValues { $0.sorted() }
        notificationServices[id] = notifiable
        connectionPeers[id] = (parsed.role, parsed.generation)
        if let value = value["otaBlock"], Self.boolean(value) == nil { throw invalidServerResponse() }
        let dataRequired: Set<String> = ["00002760-08c2-11e1-9073-0e8ac72e0001", "00002760-08c2-11e1-9073-0e8ac72e0002"]
        let controlRequired: Set<String> = ["00002760-08c2-11e1-9073-0e8ac72e5401", "00002760-08c2-11e1-9073-0e8ac72e5402"]
        let otaSupported = device.role != .ring
            && dataRequired.isSubset(of: otaCharacteristics["00002760-08c2-11e1-9073-0e8ac72e1001"] ?? [])
            && controlRequired.isSubset(of: otaCharacteristics["00002760-08c2-11e1-9073-0e8ac72e5450"] ?? [])
        connectionOta[id] = (otaSupported, otaSupported && Self.boolean(value["otaBlock"]) == true)
        if device.role != .ring { discoveredG2Ota = otaSupported }
        do {
            let negotiated: [String: Any]
            do { negotiated = try await request("request_mtu", fields: ["connectionId": id, "mtu": 247]) }
            catch TransportError.bridge(let code, _) where Self.errorCodes.contains(code) {
                // The connection would carry frames of the wrong size, so it ends here.
                throw TransportError.bridge(code: "mtu_failed", message: "MTU request failed")
            }
            guard negotiated["connectionId"] as? String == id,
                  let mtuValue = Self.unsignedInteger(negotiated["mtu"]), (23...517).contains(mtuValue),
                  let previous = Self.unsignedInteger(negotiated["previousMtu"]), previous == initialMTU else { throw invalidServerResponse() }
            let mtu = Int(mtuValue)
            connections[id] = mtu
            return GattConnection(id: id, role: device.role, mtu: mtu)
        } catch {
            _ = try? await request("disconnect", fields: ["connectionId": id])
            connections.removeValue(forKey: id)
            connectionCharacteristics.removeValue(forKey: id)
            connectionInventory.removeValue(forKey: id)
            notificationServices.removeValue(forKey: id)
            connectionPeers.removeValue(forKey: id)
            connectionOta.removeValue(forKey: id)
            notificationSequence.removeValue(forKey: id)
            throw error
        }
    }

    /// Request a new raw GATT MTU for a standalone transport connection.
    /// Do not change an MTU behind an active EvenRealitiesClient session: its
    /// Rust session must use the same negotiated value for frame sizing.
    public func requestMtu(_ connection: GattConnection, mtu: Int) async throws -> GattConnection {
        guard let previous = connections[connection.id], connectionPeers[connection.id]?.role == connection.role else { throw connectionFailure(connection.id) }
        guard (23...517).contains(mtu) else { throw TransportError.bridge(code: "INVALID_MTU", message: "MTU must be between 23 and 517.") }
        let result = try await request("request_mtu", fields: ["connectionId": connection.id, "mtu": mtu])
        guard result["connectionId"] as? String == connection.id,
              let actual = Self.unsignedInteger(result["mtu"]), (23...517).contains(actual),
              Self.unsignedInteger(result["previousMtu"]) == UInt64(previous) else { throw invalidServerResponse() }
        connections[connection.id] = Int(actual)
        return GattConnection(id: connection.id, role: connection.role, mtu: Int(actual))
    }

    public func disconnect(_ connection: GattConnection) async throws {
        let result = try await request("disconnect", fields: ["connectionId": connection.id])
        guard result["connectionId"] as? String == connection.id, Self.boolean(result["disconnected"]) == true else { throw invalidServerResponse() }
        connections.removeValue(forKey: connection.id)
        connectionCharacteristics.removeValue(forKey: connection.id)
        connectionInventory.removeValue(forKey: connection.id)
        notificationServices.removeValue(forKey: connection.id)
        connectionPeers.removeValue(forKey: connection.id)
        connectionOta.removeValue(forKey: connection.id)
        notificationSequence.removeValue(forKey: connection.id)
        failConnectionRequests(connection.id)
    }

    /// The most recent bridge sequence for a live connection. Read this inside
    /// the notification callback to correlate that notification with host events.
    public func lastNotificationSequence(for connection: GattConnection) -> UInt64? {
        guard connections[connection.id] != nil, connectionPeers[connection.id]?.role == connection.role else { return nil }
        return notificationSequence[connection.id]
    }

    public func hasCharacteristic(_ connection: GattConnection, characteristic: String) throws -> Bool {
        guard connections[connection.id] != nil, let discovered = connectionCharacteristics[connection.id] else { throw connectionFailure(connection.id) }
        return discovered.contains(characteristic.lowercased())
    }

    /// Discovered service UUIDs and their characteristic UUIDs on an open link.
    public func characteristicInventory(_ connection: GattConnection) throws -> [String: [String]] {
        guard let inventory = connectionInventory[connection.id] else { throw connectionFailure(connection.id) }
        return inventory
    }

    /// The emulator brings its own radio, so the phone's adapter and permissions do not matter.
    public var bluetoothReady: Bool? { true }

    public func supportsR1Dfu(_ connection: GattConnection) -> Bool { capabilities.r1Dfu }

    public func subscribe(_ connection: GattConnection, characteristic: String, enabled: Bool) async throws {
        guard connections[connection.id] != nil else { throw connectionFailure(connection.id) }
        guard UUID(uuidString: characteristic) != nil else { throw TransportError.invalidResponse }
        let result = try await request("subscribe", fields: ["connectionId": connection.id, "characteristic": characteristic, "enable": enabled])
        guard Self.matches(result, connection: connection.id, characteristic: characteristic), Self.boolean(result["subscribed"]) == enabled else { throw invalidServerResponse() }
    }

    public func read(_ connection: GattConnection, characteristic: String) async throws -> Data {
        guard connections[connection.id] != nil, connectionPeers[connection.id]?.role == connection.role else { throw connectionFailure(connection.id) }
        let canonical = try validateRawCharacteristic(role: connection.role.coreRole, characteristic: characteristic)
        let response = try await request("read", fields: ["connectionId": connection.id, "characteristic": canonical])
        guard Self.matches(response, connection: connection.id, characteristic: canonical), let encoded = response["data"] as? String, let value = Data(base64Encoded: encoded), value.base64EncodedString() == encoded else { throw invalidServerResponse() }
        return value
    }

    public func write(_ connection: GattConnection, characteristic: String, data: Data, withResponse: Bool) async throws {
        guard let mtu = connections[connection.id] else { throw connectionFailure(connection.id) }
        guard UUID(uuidString: characteristic) != nil else { throw TransportError.invalidResponse }
        guard data.count <= mtu - 3 else { throw TransportError.payloadTooLarge }
        try await enqueueWrite(connection, characteristic: characteristic, data: data, withResponse: withResponse, otaBlock: false)
    }

    /// The bridge accepts canonical OTA blocks as one ordered request; every frame must fit the negotiated MTU.
    public func writeOtaBlock(_ connection: GattConnection, data: Data) async throws {
        guard let mtu = connections[connection.id] else { throw connectionFailure(connection.id) }
        guard connectionOta[connection.id]?.batch == true else { throw TransportError.characteristicUnavailable("G2 OTA batch") }
        guard validateG2OtaBlock(data: data, mtu: UInt16(clamping: mtu)) else { throw TransportError.invalidResponse }
        try await enqueueWrite(connection, characteristic: "00002760-08c2-11e1-9073-0e8ac72e0001", data: data, withResponse: false, otaBlock: true)
    }

    public func otaCapability(_ connection: GattConnection) throws -> (supported: Bool, batch: Bool) {
        guard let value = connectionOta[connection.id] else { throw connectionFailure(connection.id) }
        return value
    }

    private func enqueueWrite(_ connection: GattConnection, characteristic: String, data: Data, withResponse: Bool, otaBlock: Bool) async throws {
        guard queuedWrites < maxQueuedWrites else { throw TransportError.operationInProgress }
        queuedWrites += 1
        defer { queuedWrites -= 1 }
        let previous = lastWrite
        let task = Task { @MainActor in
            if let previous { _ = try? await previous.value }
            try Task.checkCancellation()
            guard self.connections[connection.id] != nil else { throw self.connectionFailure(connection.id) }
            let isDfuExecute = characteristic.lowercased() == "8ec90001-f315-4f60-9fb8-838830daea50" && data == Data([0x04])
            var fields: [String: Any] = ["connectionId": connection.id, "characteristic": characteristic, "data": data.base64EncodedString(), "withResponse": withResponse]
            if otaBlock { fields["otaBlock"] = true }
            let otaEnd = characteristic.lowercased() == "00002760-08c2-11e1-9073-0e8ac72e0001"
                && data.count >= 9 && data[0] == 0xaa && data[1] == 0x21
                && data[4] == 1 && data[5] == 1 && data[6] == 0xc0 && data[8] == 3
            let budget: UInt64? = otaEnd ? max(self.timeoutNanoseconds, self.firmwareEndTimeoutNanoseconds)
                : (isDfuExecute || otaBlock ? max(self.timeoutNanoseconds, self.firmwareTimeoutNanoseconds) : nil)
            let result = try await self.request("write", fields: fields, timeout: budget)
            guard Self.matches(result, connection: connection.id, characteristic: characteristic),
                  Self.unsignedInteger(result["written"]) == UInt64(data.count), Self.boolean(result["withResponse"]) == withResponse else { throw self.invalidServerResponse() }
        }
        lastWrite = task
        try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
    }

    public func close() async {
        permanentlyClosed = true
        endConnection(TransportError.connectionClosed, generation: socketGeneration)
    }

    private func reconnectIfNeeded() throws {
        guard !permanentlyClosed else { throw TransportError.bridge(code: "transport_disposed", message: "The emulator transport is closed.") }
        guard closed else { return }
        socketGeneration &+= 1
        socket = socketFactory(configuration)
        closed = false
        socket.resume()
        let current = socket
        let generation = socketGeneration
        reader = Task { [weak self] in await self?.receiveLoop(current, generation: generation) }
    }

    private func request(_ type: String, fields: [String: Any] = [:], timeout: UInt64? = nil) async throws -> [String: Any] {
        guard !permanentlyClosed else { throw TransportError.bridge(code: "transport_disposed", message: "The emulator transport is closed.") }
        guard !closed else { throw TransportError.connectionClosed }
        try Task.checkCancellation()
        nextID += 1
        let id = "swift-\(nextID)"
        let generation = socketGeneration
        let current = socket
        var message = fields
        message["type"] = type
        message["requestId"] = id
        let bytes = try JSONSerialization.data(withJSONObject: message)
        guard let text = String(data: bytes, encoding: .utf8) else { throw TransportError.invalidResponse }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                guard !Task.isCancelled else { continuation.resume(throwing: CancellationError()); return }
                pending[id] = continuation
                pendingCommands[id] = type
                if let connectionID = fields["connectionId"] as? String { pendingConnections[id] = (connectionID, type) }
                Task { [weak self] in
                    guard let self, self.pending[id] != nil, self.socketGeneration == generation else { return }
                    do { try await current.send(.string(text)) }
                    catch { self.endConnection(error, generation: generation) }
                }
                timeouts[id] = Task { [weak self] in
                    guard let self else { return }
                    do { try await Task.sleep(nanoseconds: timeout ?? self.timeoutNanoseconds) } catch { return }
                    guard !Task.isCancelled, self.pending[id] != nil else { return }
                    self.timedOutCommand = type
                    self.endConnection(TransportError.bridge(code: "TIMEOUT", message: "The emulator did not respond."), generation: generation)
                }
            }
        } onCancel: { [weak self] in
            Task { @MainActor in
                guard let self, self.pending[id] != nil else { return }
                self.endConnection(CancellationError(), generation: generation)
            }
        }
    }

    private func receiveLoop(_ current: any BridgeSocket, generation: UInt64) async {
        do {
            while !closed && generation == socketGeneration {
                let frame = try await current.receive()
                guard !closed, generation == socketGeneration else { return }
                let data: Data
                switch frame {
                case .string(let text): data = Data(text.utf8)
                case .data:
                    recordDiagnostic("malformed_message", "Binary bridge message was ignored.")
                    if pending.isEmpty { continue }
                    throw TransportError.invalidResponse
                @unknown default: throw TransportError.invalidResponse
                }
                guard let message = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
                      let type = message["type"] as? String, let text = String(data: data, encoding: .utf8) else {
                    recordDiagnostic("malformed_message", "Malformed bridge message was ignored.")
                    if pending.isEmpty { continue }
                    throw TransportError.invalidResponse
                }
                if !isValidGattServerMessage(text: text) {
                    recordDiagnostic("malformed_message", "Invalid bridge message was ignored.")
                    if ["advertisement", "notification", "disconnected"].contains(type) { continue }
                    if let id = message["requestId"] as? String, !id.isEmpty, pending[id] == nil { continue }
                    if pending.isEmpty { continue }
                    throw TransportError.invalidResponse
                }
                if type == "response" || type == "error" {
                    if type == "error" && (!Self.errorCodes.contains(message["code"] as? String ?? "") || (message["message"] as? String)?.isEmpty != false) { throw TransportError.invalidResponse }
                    if type == "error", message["requestId"] is NSNull { continue }
                    guard let id = message["requestId"] as? String, !id.isEmpty else { throw TransportError.invalidResponse }
                    guard let expected = pendingCommands[id] else { continue }
                    if type == "response" && message["command"] as? String != expected {
                        recordDiagnostic("protocol_error", "A bridge response did not match its request.")
                        throw TransportError.invalidResponse
                    }
                    guard let continuation = pending.removeValue(forKey: id) else { continue }
                    pendingCommands.removeValue(forKey: id)
                    pendingConnections.removeValue(forKey: id)
                    timeouts.removeValue(forKey: id)?.cancel()
                    if type == "error" {
                        continuation.resume(throwing: TransportError.bridge(code: message["code"] as? String ?? "UNKNOWN", message: message["message"] as? String ?? "The emulator request failed."))
                    } else if let result = message["result"] as? [String: Any] {
                        continuation.resume(returning: result)
                    } else { continuation.resume(throwing: TransportError.invalidResponse); throw TransportError.invalidResponse }
                } else {
                    guard ["advertisement", "notification", "disconnected"].contains(type) else { throw TransportError.invalidResponse }
                    handleEvent(type, message)
                }
            }
        } catch {
            endConnection(error, generation: generation)
        }
    }

    private func recordDiagnostic(_ kind: String, _ message: String) {
        if kind == "malformed_message" { malformedMessageCount += 1 }
        diagnostics.append(GattDiagnostic(kind: kind, message: message, peer: nil, generation: nil))
        if diagnostics.count > 128 { diagnostics.removeFirst(diagnostics.count - 128) }
    }

    private func endConnection(_ error: Error, generation: UInt64) {
        guard generation == socketGeneration, !closed else { return }
        if !permanentlyClosed && !(error is CancellationError) {
            if case TransportError.invalidResponse = error {}
            else if case TransportError.bridge(let code, _) = error, code == "TIMEOUT" {
                recordDiagnostic("request_timeout", "The emulator request timed out.")
            } else { recordDiagnostic("socket_error", "The emulator WebSocket failed.") }
        }
        // Without a close frame the network dropped the socket. Any code in one means the bridge closed it on purpose.
        let dropped = [.invalid, .abnormalClosure].contains(socket.closeCode)
        closed = true
        reader?.cancel()
        socket.cancel(with: .goingAway, reason: nil)
        failPending(error)
        let ids = Array(connections.keys)
        connections.removeAll()
        connectionCharacteristics.removeAll()
        connectionInventory.removeAll()
        notificationServices.removeAll()
        connectionPeers.removeAll()
        connectionOta.removeAll()
        g2LeftMicrophone = false
        discoveredG2Ota = false
        notificationSequence.removeAll()
        let retryable: Bool
        if permanentlyClosed || error is CancellationError { retryable = false }
        else if case TransportError.invalidResponse = error { retryable = false }
        else { retryable = dropped }
        for id in ids { onEvent?(.disconnected(connectionID: id, reason: error.localizedDescription, retryable: retryable)) }
    }

    private func handleEvent(_ type: String, _ message: [String: Any]) {
        switch type {
        case "advertisement":
            guard let advertisement = message["advertisement"] as? [String: Any],
                  Self.validAdvertisement(advertisement),
                  let id = advertisement["peer"] as? String,
                  let role = DeviceRole(rawValue: id),
                  let name = advertisement["name"] as? String,
                  let firmware = advertisement["emulator"] as? [String: Any],
                  firmware["backend"] as? String == "renode",
                  Self.boolean(firmware["executesFirmware"]) == true else { return }
            verifiedFirmwareMetadata = true
            modeledRingBindingSupported = Self.boolean(firmware["modeledRingBinding"]) ?? false
            onEvent?(.device(Device(id: id, name: name, role: role, rssi: advertisement["rssi"] as? Int, address: advertisement["address"] as? String)))
        case "notification":
            guard let id = message["connectionId"] as? String,
                  connections[id] != nil,
                  let peer = connectionPeers[id],
                  message["peer"] as? String == peer.role.rawValue,
                  Self.unsignedInteger(message["generation"]) == UInt64(peer.generation),
                  let characteristic = message["characteristic"] as? String,
                  UUID(uuidString: characteristic) != nil,
                  let service = message["service"] as? String,
                  notificationServices[id]?[characteristic.lowercased()] == service.lowercased(),
                  let encoded = message["data"] as? String,
                  let data = Data(base64Encoded: encoded), data.base64EncodedString() == encoded,
                  let length = Self.unsignedInteger(message["length"]), length == UInt64(data.count),
                  let sequence = Self.unsignedInteger(message["seq"]),
                  let timestamp = Self.unsignedInteger(message["timeMs"]), timestamp <= UInt64(Int64.max),
                  sequence > (notificationSequence[id] ?? 0) else { return }
            notificationSequence[id] = sequence
            onEvent?(.notification(connectionID: id, characteristic: characteristic, value: data, deviceTimeMs: Int64(timestamp)))
        case "disconnected":
            guard let id = message["connectionId"] as? String,
                  let peer = connectionPeers[id],
                  message["peer"] as? String == peer.role.rawValue,
                  Self.unsignedInteger(message["generation"]) == UInt64(peer.generation),
                  let reason = message["reason"] as? String, ["requested", "replaced", "peer_disconnected", "socket_closed", "bridge_closed", "error"].contains(reason),
                  connections.removeValue(forKey: id) != nil else { return }
            if reason == "replaced" {
                replacedConnectionIDs.append(id)
                if replacedConnectionIDs.count > 128 { replacedConnectionIDs.removeFirst() }
            }
            connectionCharacteristics.removeValue(forKey: id)
            connectionInventory.removeValue(forKey: id)
            notificationServices.removeValue(forKey: id)
            connectionPeers.removeValue(forKey: id)
            connectionOta.removeValue(forKey: id)
            notificationSequence.removeValue(forKey: id)
            failConnectionRequests(id)
            onEvent?(.disconnected(connectionID: id, reason: message["reason"] as? String ?? "Disconnected"))
        default: break
        }
    }

    private func connectionFailure(_ id: String) -> TransportError {
        if permanentlyClosed { return .bridge(code: "transport_disposed", message: "The emulator transport is closed.") }
        if replacedConnectionIDs.contains(id) { return .bridge(code: "stale_connection", message: "The connection was replaced.") }
        return .connectionClosed
    }

    private func failPending(_ error: Error) {
        let values = pending.values
        pending.removeAll()
        pendingConnections.removeAll()
        pendingCommands.removeAll()
        timeouts.values.forEach { $0.cancel() }
        timeouts.removeAll()
        for continuation in values { continuation.resume(throwing: error) }
    }

    private func failConnectionRequests(_ connectionID: String) {
        let ids = pendingConnections.compactMap { id, request in
            request.connectionID == connectionID && request.type != "disconnect" ? id : nil
        }
        for id in ids {
            pendingConnections.removeValue(forKey: id)
            pendingCommands.removeValue(forKey: id)
            timeouts.removeValue(forKey: id)?.cancel()
            pending.removeValue(forKey: id)?.resume(throwing: TransportError.connectionClosed)
        }
    }

    private static func parseConnectionID(_ id: String) -> (role: DeviceRole, generation: UInt32)? {
        let parts = id.split(separator: "-", omittingEmptySubsequences: false)
        guard parts.count == 3, parts[0] == "conn", let role = DeviceRole(rawValue: String(parts[1])),
              let generation = UInt32(parts[2]), generation > 0, String(generation) == parts[2] else { return nil }
        return (role, generation)
    }

    private static func unsignedInteger(_ value: Any?) -> UInt64? {
        guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() else { return nil }
        let double = number.doubleValue
        guard double.isFinite, double >= 0, double <= 9_007_199_254_740_991, double.rounded(.towardZero) == double else { return nil }
        return UInt64(double)
    }

    private func invalidServerResponse() -> TransportError {
        endConnection(TransportError.invalidResponse, generation: socketGeneration)
        return .invalidResponse
    }

    private static func boolean(_ value: Any?) -> Bool? {
        guard let number = value as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID() else { return nil }
        return number.boolValue
    }

    private static func validAddress(_ value: String) -> Bool {
        let parts = value.split(separator: ":", omittingEmptySubsequences: false)
        return parts.count == 6 && parts.allSatisfy { $0.count == 2 && UInt8($0, radix: 16) != nil }
    }

    private static func validAdvertisement(_ value: [String: Any]) -> Bool {
        guard let peer = value["peer"] as? String, DeviceRole(rawValue: peer) != nil,
              let name = value["name"] as? String, !name.isEmpty,
              let address = value["address"] as? String, validAddress(address),
              boolean(value["connectable"]) != nil,
              let services = value["serviceUuids"] as? [String], services.allSatisfy({ UUID(uuidString: $0) != nil }),
              let firmware = value["emulator"] as? [String: Any], firmware["backend"] as? String == "renode",
              boolean(firmware["executesFirmware"]) == true else { return false }
        return true
    }

    private static func matches(_ value: [String: Any], connection: String, characteristic: String) -> Bool {
        value["connectionId"] as? String == connection && (value["characteristic"] as? String)?.lowercased() == characteristic.lowercased()
    }

    private static let errorCodes: Set<String> = [
        "INVALID_JSON", "INVALID_MESSAGE", "INVALID_REQUEST_ID", "UNKNOWN_COMMAND", "UNKNOWN_PEER",
        "INVALID_CONNECTION_ID", "UNKNOWN_CONNECTION", "STALE_CONNECTION", "CONNECTION_CLOSED",
        "INVALID_BASE64", "UNKNOWN_CHARACTERISTIC", "CHARACTERISTIC_NOT_AVAILABLE", "CHARACTERISTIC_NOT_READABLE",
        "CHARACTERISTIC_NOT_WRITABLE", "CHARACTERISTIC_NOT_NOTIFIABLE", "WRITE_TYPE_NOT_SUPPORTED",
        "PAYLOAD_TOO_LARGE", "MTU_EXCEEDED", "INVALID_MTU", "QUEUE_OVERFLOW", "ATT_ERROR", "EMULATOR_ERROR", "INTERNAL_ERROR"
    ]
}
