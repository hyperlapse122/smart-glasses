import CoreBluetooth
import Foundation
import EvenRealitiesCore

/// Runs the Rust R1 DFU state machines on a dedicated transport. Supply firmware
/// bytes obtained under the project's firmware policy; construction validates them
/// before disconnecting the active SDK session.
@MainActor
public final class R1FirmwareUpdater {
    public struct Status {
        public let entry: R1DfuEntryProgress?
        public let transfer: R1DfuProgress?
        public let message: String?
        public let entryEvents: [R1DfuEntryEvent]
        public let transferEvents: [R1DfuEvent]
        public let notices: [R1DfuNotice]
        /// A stable reason for `message`, such as `r1_dfu_timeout` or `session_release_failed`.
        public let errorCode: String?
    }

    public var onStatus: ((Status) -> Void)?
    /// How each update ended, or why it did not start.
    public var onResult: ((R1FirmwareResult) -> Void)?
    private let transport: any GattDiscoveryTransport
    private let releaseSession: () async throws -> Void
    private let resolveBootloader: (String) async throws -> String
    private let makeTransfer: (String, Data, Data) throws -> any R1FirmwareTransferProtocol
    private var entry: R1DfuEntry?
    private var transfer: (any R1FirmwareTransferProtocol)?
    private var connection: GattConnection?
    private var activeGeneration: UInt64 = 0
    private var changed: CheckedContinuation<Void, Never>?
    private var changePending = false
    private var busy = false
    private var lost = false
    private var cancelled = false
    private var releasing: Task<Void, Never>?
    private let clock: DeviceClock
    private var failureCode: String?

    public init(transport: any GattDiscoveryTransport,
                releaseSession: @escaping () async throws -> Void,
                resolveBootloader: @escaping (String) async throws -> String = { $0 }) {
        self.transport = transport
        clock = DeviceClock()
        self.releaseSession = releaseSession
        self.resolveBootloader = resolveBootloader
        self.makeTransfer = { try R1FirmwareTransfer(version: $0, initPacket: $1, application: $2) }
    }

    init(transport: any GattDiscoveryTransport, releaseSession: @escaping () async throws -> Void, clock: DeviceClock? = nil,
         makeTransfer: @escaping (String, Data, Data) throws -> any R1FirmwareTransferProtocol = { try R1FirmwareTransfer(version: $0, initPacket: $1, application: $2) }) {
        self.transport = transport; self.clock = clock ?? DeviceClock(); self.releaseSession = releaseSession
        self.resolveBootloader = { $0 }; self.makeTransfer = makeTransfer
    }

    /// When using the firmware bridge, use `emulated: true` for its shorter
    /// documented transition delays. This method does not reconnect the SDK session.
    public func update(peer: String, version: String, initPacket: Data, application: Data,
                       emulated: Bool = false) async throws {
        guard !busy else {
            onResult?(.rejected(code: "r1_dfu_busy", message: "An R1 DFU transfer is already running"))
            throw TransportError.operationInProgress
        }
        guard !peer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw TransportError.deviceUnavailable }
        let transfer: any R1FirmwareTransferProtocol
        do { transfer = try makeTransfer(version, initPacket, application) } catch {
            // The session keeps its link: nothing was released for an image that cannot be installed.
            failureCode = "r1_pin_mismatch"
            publish(error.localizedDescription)
            onResult?(.failed(code: "r1_pin_mismatch", message: error.localizedDescription))
            throw error
        }
        let now = now()
        let entry = try emulated
            ? R1DfuEntry.withTiming(peer: peer, nowMs: now, disconnectTimeoutMs: 300, buttonlessDelayMs: 0, probeDelayMs: 0)
            : R1DfuEntry(peer: peer, nowMs: now)
        busy = true; self.entry = entry; self.transfer = transfer; lost = false; cancelled = false; failureCode = nil; releasing = nil
        transport.onEvent = { [weak self] event in self?.receive(event) }
        if let transport = transport as? any DeviceClockTransport { clock.attach(transport) }
        // A cancelled task drops the whole link in the middle of a write, so the work runs in a task of its own.
        let work = Task { try await run(entry, transfer, version: version) }
        try await withTaskCancellationHandler { try await work.value } onCancel: {
            Task { @MainActor in await self.cancel() }
        }
    }

    private func run(_ entry: R1DfuEntry, _ transfer: any R1FirmwareTransferProtocol, version: String) async throws {
        do {
            try await runEntry(entry)
            try await runTransfer(transfer)
            await cleanup()
            onResult?(.complete(version: version))
        } catch let failure {
            // Closing the transport to cancel makes the running write fail; that is still a cancellation.
            let error: Error = cancelled ? CancellationError() : failure
            failureCode = error is CancellationError ? nil : reason(for: error)
            try? entry.cancel(); try? transfer.cancel()
            publish(error is CancellationError ? nil : error.localizedDescription)
            let result = Self.result(of: error, code: failureCode)
            await cleanup()
            onResult?(result)
            throw error
        }
    }

    /// Cancels an active operation and releases the dedicated transport.
    public func cancel() async {
        guard busy else { return }
        cancelled = true
        try? entry?.cancel(); try? transfer?.cancel()
        signal()
        await releaseLink()
    }

    /// Disconnects before it closes, because a ring whose link is only dropped still counts the phone as connected.
    private func releaseLink() async {
        let release = releasing ?? Task { [transport, connection] in
            if let connection {
                let limit = Task {
                    try await Task.sleep(nanoseconds: 5_000_000_000)
                    await transport.close()
                }
                try? await transport.disconnect(connection)
                limit.cancel()
            }
            await transport.close()
        }
        releasing = release
        await release.value
    }

    private static func result(of error: Error, code: String?) -> R1FirmwareResult {
        guard let code else { return .cancelled }
        return code == "session_release_failed" ? .rejected(code: code, message: error.localizedDescription)
            : .failed(code: code, message: error.localizedDescription)
    }

    private func now() -> UInt64 { UInt64(max(clock.now(), 0)) }

    private func reason(for error: Error) -> String {
        if case TransportError.bridge(let code, _) = error, Self.pairingCodes.contains(code) { return code }
        if let failureCode { return failureCode }
        if (try? entry?.progress().phase) != .ready { return "r1_dfu_entry_failed" }
        switch try? transfer?.progress().errorCode {
        case .crcMismatch: return "r1_dfu_crc_mismatch"
        case .offsetInvalid: return "r1_dfu_offset_invalid"
        case .invalidObjectSize: return "r1_dfu_max_size"
        case .timeout: return "r1_dfu_timeout"
        case .transport: return "r1_dfu_transport"
        case .protocol: return "r1_dfu_protocol"
        case nil: return "r1_dfu_failed"
        }
    }

    private static let pairingCodes = ["r1_bond_required", "ble_auth_required"]

    /// A ring without the buttonless service already runs its bootloader.
    private static func isMissingProfile(_ error: Error) -> Bool {
        switch error {
        case TransportError.characteristicUnavailable: true
        case TransportError.bridge(let code, _): ["service_not_found", "characteristic_not_found"].contains(code.lowercased())
        default: false
        }
    }

    private static func pairingFailure(_ error: Error) -> TransportError? {
        let code: String
        if let att = error as? CBATTError,
           [.insufficientAuthentication, .insufficientEncryption, .insufficientEncryptionKeySize].contains(att.code) {
            code = "ble_auth_required"
        } else if case TransportError.bridge(let transportCode, _) = error,
                  pairingCodes.contains(transportCode) {
            code = transportCode
        } else {
            return nil
        }
        return .bridge(code: code, message: "\(error.localizedDescription) Pair R1 in Bluetooth settings, then try the firmware update again.")
    }

    private func publish(_ message: String? = nil) {
        let entryEvents = (try? entry?.drainEvents()) ?? []
        let transferEvents = (try? transfer?.drainEvents()) ?? []
        let notices = (try? transfer?.drainNotices()) ?? []
        onStatus?(Status(entry: try? entry?.progress(), transfer: try? transfer?.progress(), message: message,
                         entryEvents: entryEvents, transferEvents: transferEvents, notices: notices,
                         errorCode: message == nil ? nil : failureCode))
    }
    private func signal() {
        if let changed { self.changed = nil; changed.resume() } else { changePending = true }
    }
    private func wait(until deadline: UInt64) async {
        if changePending { changePending = false; return }
        let cancelTimer = clock.schedule(at: Int64(clamping: deadline)) { [weak self] in self?.signal() }
        defer { cancelTimer() }
        await withCheckedContinuation { continuation in changed = continuation }
    }

    private func beforeDeadline<T: Sendable>(_ deadline: UInt64, operation: @escaping @MainActor () async throws -> T) async throws -> T {
        try await withThrowingTaskGroup(of: T.self) { group in
            group.addTask { @MainActor in try await operation() }
            group.addTask { @MainActor [self, clock] in
                try await clock.sleep(until: Int64(clamping: deadline))
                try Task.checkCancellation()
                await releaseLink()
                throw TransportError.bridge(code: "TIMEOUT", message: "The R1 firmware operation timed out.")
            }
            defer { group.cancelAll() }
            guard let result = try await group.next() else { throw CancellationError() }
            return result
        }
    }

    private func receive(_ event: TransportEvent) {
        switch event {
        case .disconnected(let id, _, _):
            guard connection?.id == id else { return }
            connection = nil; lost = true
            _ = try? entry?.disconnected(generation: activeGeneration, nowMs: now())
            signal()
        case .notification(let id, let characteristic, let data, _):
            guard connection?.id == id else { return }
            guard characteristic.lowercased() == "8ec90001-f315-4f60-9fb8-838830daea50" else { return }
            if (try? entry?.progress().phase) == .ready {
                _ = try? transfer?.notification(bytes: data, nowMs: now())
                signal()
            }
        case .device: break
        }
    }

    private func runEntry(_ entry: R1DfuEntry) async throws {
        while true {
            let pending = try entry.effect(nowMs: now())
            let progress = try entry.progress()
            publish()
            switch progress.phase {
            case .ready: return
            case .failed:
                let detail = progress.error ?? "R1 DFU entry failed"
                if progress.failedStep == .disconnectSession {
                    failureCode = "session_release_failed"
                    throw TransportError.bridge(code: "DFU_ENTRY", message: "Could not release the session r1 link: \(detail)")
                }
                throw TransportError.bridge(code: "DFU_ENTRY", message: detail)
            case .cancelled: throw CancellationError()
            case .running: break
            }
            guard let effect = pending else { throw TransportError.invalidResponse }
            if now() < effect.readyAtMs { await wait(until: effect.readyAtMs); continue }
            if effect.kind == .awaitDisconnect { await wait(until: effect.deadlineMs); continue }
            activeGeneration = effect.generation
            var outcome: R1DfuEntryOutcome = .succeeded
            var resolved: String?
            var detail: String?
            var pairingError: TransportError?
            do {
                try await beforeDeadline(effect.deadlineMs) { [self] in
                switch effect.kind {
                case .disconnectSession: try await releaseSession()
                case .connectButtonless, .connectBootloader:
                    let peer = effect.kind == .connectBootloader ? try await resolveBootloader(effect.peer) : effect.peer
                    let current: GattConnection
                    do { current = try await transport.connectFirmware(Device(id: peer, name: "R1", role: .ring)) }
                    catch where effect.kind == .connectButtonless && Self.isMissingProfile(error) {
                        outcome = .characteristicMissing
                        return
                    }
                    connection = current; lost = false; resolved = peer
                    guard current.role == .ring else {
                        failureCode = "wrong_device_role"
                        throw TransportError.deviceUnavailable
                    }
                    guard transport.supportsR1Dfu(current) else {
                        failureCode = "r1_dfu_unsupported"
                        throw TransportError.bridge(code: "r1_dfu_unsupported", message: "This connection does not support R1 firmware updates")
                    }
                    guard let characteristic = effect.characteristic else { throw TransportError.invalidResponse }
                    if try !transport.hasCharacteristic(current, characteristic: characteristic) {
                        if effect.kind == .connectButtonless { outcome = .characteristicMissing }
                        else { throw TransportError.characteristicUnavailable(characteristic) }
                    }
                    if effect.kind == .connectBootloader {
                        let packet = "8ec90002-f315-4f60-9fb8-838830daea50"
                        guard try transport.hasCharacteristic(current, characteristic: packet) else {
                            throw TransportError.characteristicUnavailable(packet)
                        }
                    }
                case .subscribeButtonless, .subscribeBootloader:
                    guard let connection, let characteristic = effect.characteristic else { throw TransportError.connectionClosed }
                    try await transport.subscribe(connection, characteristic: characteristic, enabled: true)
                case .enterButtonless:
                    guard let connection, let characteristic = effect.characteristic else { throw TransportError.connectionClosed }
                    try await transport.write(connection, characteristic: characteristic, data: effect.data, withResponse: effect.withResponse)
                case .disconnectButtonless:
                    if let connection { try await transport.disconnect(connection); self.connection = nil }
                case .verifyMtu:
                    guard let connection, connection.mtu >= Int(effect.minimumMtu) else { throw TransportError.invalidResponse }
                case .awaitDisconnect: break
                }
                }
            } catch {
                if error is CancellationError { throw error }
                pairingError = Self.pairingFailure(error)
                outcome = .failed; detail = (pairingError as Error? ?? error).localizedDescription
            }
            let accepted = try entry.complete(ticket: effect.ticket, generation: effect.generation, outcome: outcome,
                                              resolvedPeer: resolved, error: detail, nowMs: now())
            if accepted, let pairingError { throw pairingError }
        }
    }

    private func runTransfer(_ transfer: any R1FirmwareTransferProtocol) async throws {
        while true {
            let progress = try transfer.progress(); publish()
            switch progress.phase {
            case .complete: return
            case .cancelled: throw CancellationError()
            case .failed: throw TransportError.bridge(code: "DFU_TRANSFER", message: progress.error ?? "R1 transfer failed")
            default: break
            }
            if lost { failureCode = "disconnected"; throw TransportError.connectionClosed }
            if let write = try transfer.nextWrite(nowMs: now()) {
                guard let connection else { throw TransportError.connectionClosed }
                do {
                    let isExecute = write.characteristic.lowercased() == "8ec90001-f315-4f60-9fb8-838830daea50" && write.data == Data([0x04])
                    try await beforeDeadline(now() + (isExecute ? 120_000 : 30_000)) {
                        try await self.transport.write(connection, characteristic: write.characteristic, data: write.data, withResponse: write.withResponse)
                    }
                    _ = try transfer.writeCompleted(ticket: write.ticket, error: nil, nowMs: now())
                } catch {
                    let failure = Self.pairingFailure(error) as Error? ?? error
                    _ = try? transfer.writeCompleted(ticket: write.ticket, error: failure.localizedDescription, nowMs: now())
                    throw failure
                }
            } else {
                let state = try transfer.progress()
                let deadline = state.deadlineMs ?? max(now() + 1, state.readyAtMs)
                await wait(until: deadline)
            }
        }
    }

    private func cleanup() async {
        transport.onEvent = nil
        await releaseLink()
        connection = nil
        clock.close()
        entry = nil; transfer = nil; busy = false
    }
}
