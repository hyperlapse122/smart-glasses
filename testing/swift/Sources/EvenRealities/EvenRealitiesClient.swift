import Foundation
import Combine
@_exported import EvenRealitiesCore

/// Owns a Rust session and applies its transport effects on the main actor.
@MainActor
public final class EvenRealitiesClient: ObservableObject {
    @Published public private(set) var snapshot: SessionSnapshot
    @Published public private(set) var error: String?
    @Published public private(set) var events: [ProtocolEvent] = []
    @Published public private(set) var diagnostics: [SessionDiagnostic] = []
    /// Current discovered service and characteristic UUIDs for each connected role.
    @Published public private(set) var discoveredGatt: [DeviceRole: [String: [String]]] = [:]
    private var observedDiagnostics: [SessionDiagnostic] = []
    public var onProtocolEvent: ((ProtocolEvent) -> Void)?
    private let session: CompanionSession
    private let transport: any DeviceTransport
    private var connections: [DeviceRole: (connection: GattConnection, generation: UInt64)] = [:]
    private var pumping = false
    private var modeledCapabilityReported: Bool?
    private struct Features: Equatable {
        let evenAi: String
        let conversate: ConversateSnapshot
    }
    private var features: Features?
    private var needsPump = false
    /// Work for one role never waits for another role. Scanning has a lane of its own.
    private enum Lane: Hashable { case scan, role(DeviceRole) }
    private struct LaneWork {
        var running: TransportEffect?
        var queued: [TransportEffect] = []
        var isIdle: Bool { running == nil && queued.isEmpty }
    }
    private var lanes: [Lane: LaneWork] = [:]
    /// A waiter without a lane waits for every lane.
    private var idleWaiters: [(lane: Lane?, done: CheckedContinuation<Void, Never>)] = []
    private var releaseFailures: [DeviceRole: String] = [:]
    private var rawWaiters: [UInt64: (role: DeviceRole, done: CheckedContinuation<Void, Error>)] = [:]
    private let clock: DeviceClock
    private var cancelTimer: (@MainActor () -> Void)?
    private var timerHeldUntil = Int64.min
    private var closed = false
    private var bluetooth = BluetoothStatus.unchecked
    private let ownSecrets: [String]
    private var g2InstallEpoch: UInt64 = 0
    private var verifyingG2Installation = false
    private var g2VerificationPeers: [DeviceRole: String] = [:]
    // Fixed, payload-free lifecycle markers for tests and failure diagnosis.
    var clockFallbackReason: String? { clock.fallbackReason }
    private(set) var lifecycleMarkers: [String] = []

    private func markLifecycle(_ event: String) {
        lifecycleMarkers.append("\(clock.now()):\(event)")
        if lifecycleMarkers.count > 64 { lifecycleMarkers.removeFirst() }
    }

    public convenience init(transport: any DeviceTransport) { self.init(transport: transport, clock: DeviceClock()) }

    init(transport: any DeviceTransport, clock: DeviceClock) {
        self.transport = transport
        self.clock = clock
        ownSecrets = [(transport as? EmulatorTransport)?.token].compactMap { $0 }
        session = CompanionSession()
        try? session.setRedactedSecrets(secrets: ownSecrets)
        try? session.setBondSupported(supported: false)
        if transport is BluetoothTransport {
            try? session.setModeledRingBindingSupported(supported: false)
            modeledCapabilityReported = false
        }
        snapshot = session.snapshot()
        transport.onEvent = { [weak self] event in self?.handle(event) }
        reportEnvironment(.unchecked)
        followDevices()
    }

    /// False after a firmware emulator connects without a left lens microphone path.
    public var glassesMicrophoneSupported: Bool { (transport as? EmulatorTransport)?.g2LeftMicrophone ?? true }

    /// What the connected firmware emulator can do. Nil for a physical connection.
    public var emulatorCapabilities: EmulatorCapabilities? { (transport as? EmulatorTransport)?.capabilities }

    /// Observers hear once about each new state, not about every step that left it unchanged.
    private func publishSnapshot(_ next: SessionSnapshot? = nil) {
        let next = next ?? session.snapshot()
        // Read through their own functions, so a change in them alone must also reach observers.
        let features = Features(evenAi: session.evenAiSnapshot(), conversate: session.conversateSnapshot())
        let changed = features != self.features
        self.features = features
        if next != snapshot { snapshot = next } else if changed { objectWillChange.send() }
    }

    public func startScan() {
        execute { reportEnvironment(.checking); checkBluetooth(); try session.startScan() }
    }

    public func stopScan() {
        execute { try session.stopScan() }
    }

    public func connect(_ device: Device) {
        execute {
            try updateClock()
            try session.connect(role: device.role.coreRole, deviceId: device.id)
        }
    }

    public func disconnect(_ role: DeviceRole) {
        execute { try session.disconnect(role: role.coreRole) }
    }

    /// Releases a role and waits until its transport disconnect effect has completed.
    public func releaseForFirmware(_ role: DeviceRole) async throws {
        advance()
        if role == .ring { try session.releaseRingForFirmware() } else { try session.disconnect(role: role.coreRole) }
        error = nil
        releaseFailures[role] = nil
        publishSnapshot()
        schedulePump()
        await waitForIdle(.role(role))
        if let failure = releaseFailures[role] { throw TransportError.bridge(code: "RELEASE_FAILED", message: failure) }
        guard !connections.keys.contains(role) else { throw TransportError.connectionClosed }
    }

    /// Records how a ring update ended, or why it did not start, in the session log. A failure also becomes the
    /// error of the session and of the ring's link. Pass it to `R1FirmwareUpdater.onResult`.
    public func reportR1FirmwareResult(_ result: R1FirmwareResult) {
        session.reportR1FirmwareResult(result: result)
        showFirmwareReport()
    }

    private func showFirmwareReport() {
        snapshot = session.snapshot()
        updateDiagnostics()
    }

    public func retry(_ role: DeviceRole) {
        execute { try updateClock(); try session.retry(role: role.coreRole) }
    }

    /// Retries R1 pairing on an existing subscribed connection of the same generation.
    public func retryR1Pair() {
        execute {
            guard let entry = connections[.ring] else { throw TransportError.connectionClosed }
            try updateClock()
            try session.retryR1Pair(generation: entry.generation)
        }
    }

    public func restoreRingOwnership(_ ownership: RingOwnership) throws {
        try session.restoreRingOwnership(ownership: ownership)
        publishSnapshot()
    }

    public func sendRaw(role: DeviceRole, characteristic: String, data: Data, withResponse: Bool = false) {
        execute { try session.sendRaw(role: role.coreRole, characteristic: characteristic, data: data, withResponse: withResponse) }
    }

    /// Returns when the transport accepted the write, which does not mean that the device acted on it.
    public func sendRawConfirmed(role: DeviceRole, characteristic: String, data: Data, withResponse: Bool = false) async throws {
        guard !closed else { throw TransportError.connectionClosed }
        advance()
        let effectID = try session.sendCancellableRaw(role: role.coreRole, characteristic: characteristic, data: data, withResponse: withResponse)
        try await withCheckedThrowingContinuation { waiter in
            rawWaiters[effectID] = (role, waiter)
            schedulePump()
        }
    }

    public func sendEvenAiAsk(sessionID: UInt32, text: String) {
        execute { try session.sendEvenAiAsk(sessionId: sessionID, text: text) }
    }

    public func clearEvents() {
        execute {
            try session.performAction(actionId: "action.console.clear-logs", payloadJson: "{}")
            events.removeAll()
            diagnostics.removeAll()
            observedDiagnostics = session.sessionDiagnostics().map(Self.sanitizedDiagnostic)
        }
    }

    /// Enqueues G2 settings changes in order; other actions retain their immediate SDK behavior.
    /// A queued change is not an acknowledgement. Observe deviceSettings for completion.
    public func performAction(_ action: String, payload: String = "{}") {
        execute {
            try updateClock()
            try session.enqueueAction(actionId: action, payloadJson: payload)
            if action == "action.glassapps.clear-ota-state" || action == "action.firmware.cancel" { g2InstallEpoch &+= 1; g2VerificationPeers.removeAll() }
        }
    }

    /// Waits for the individual firmware acknowledgement of a G2 setting.
    /// Cancellation discards a queued request; an already sent write cannot be recalled.
    public func applySetting(_ action: String, payload: String = "{}") async throws -> SettingAcknowledgement {
        try Task.checkCancellation()
        advance()
        try updateClock()
        let ticket = try session.submitSetting(actionId: action, payloadJson: payload)
        publishSnapshot()
        schedulePump()
        defer { publishSnapshot(); schedulePump() }
        return try await awaitSettingTicket(ticket)
    }

    /// Restores or reports native notification-capture state to the shared session.
    public func notificationHostEvent(operation: String, payload: String) throws -> String {
        advance()
        let response = try session.notificationHostEvent(operation: operation, payloadJson: payload)
        publishSnapshot()
        schedulePump()
        return response
    }

    /// Returns the shared Even AI state as JSON.
    public func evenAiSnapshot() -> String { session.evenAiSnapshot() }

    /// Takes one completed PCM capture, if present.
    public func takeEvenAiCapture() -> Data? { session.takeEvenAiCapture() }

    /// Current shared conversation state.
    public func conversateSnapshot() -> ConversateSnapshot { session.conversateSnapshot() }

    /// Enables the shared, generation-scoped R1 health setup workflow.
    public func setGomoreAutoSetupEnabled(_ enabled: Bool) {
        execute { try session.setGomoreAutoSetupEnabled(enabled: enabled) }
    }

    public var gomoreSetup: GoMoreSetupSnapshot { session.gomoreSetup() }

    /// Submits a user-provided key. Persist it only after the returned attempt is confirmed.
    public func submitGomoreSetupKey(_ key: String) throws -> UInt64 {
        advance()
        try updateClock()
        let attempt = try session.submitGomoreSetupKey(key: key)
        publishSnapshot()
        schedulePump()
        return attempt
    }

    /// Uses the saved key, or one derived on this phone, when a ring reports that it has none.
    public func enableGomoreLocalKey(storedKey: String?) throws { try session.enableGomoreLocalKey(storedKey: storedKey) }

    /// Sends the saved or derived key. Returns nil when no ring is connected yet.
    public func activateGomoreLocalKey() throws -> UInt64? {
        try updateClock()
        let attempt = try session.activateGomoreLocalKey()
        publishSnapshot()
        schedulePump()
        return attempt
    }

    /// The key the ring last accepted. Keep it in protected storage only.
    public func acknowledgedGomoreKey() -> String? { session.acknowledgedGomoreKey() }

    /// Dashboard, case, health and list reports from the glasses.
    public var glassesStatus: GlassesStatusSnapshot { session.glassesStatus() }
    /// Motion, menu and last event of the open page.
    public var hubLiveReport: HubLiveReport { session.hubLiveReport() }

    public func notificationSnapshotJSON() -> String { session.notificationSnapshotJson() }
    public var deviceSettings: DeviceSettings { session.deviceSettings() }
    /// Last acknowledged EvenHub image operation and its bounded status events.
    public var hubImageReport: HubImageReport { session.hubImageReport() }


    /// Cancels the active G2 installation and clears its recorded status.
    public func clearFirmwareState() {
        execute { try session.performAction(actionId: "action.glassapps.clear-ota-state", payloadJson: "{}"); g2InstallEpoch &+= 1; g2VerificationPeers.removeAll() }
    }

    /// Starts a pinned G2 transfer. The caller supplies the firmware bytes.
    public func startG2FirmwareUpdate(role: DeviceRole, version: String, bundle: Data) {
        execute {
            try updateClock()
            try session.startG2FirmwareUpdate(role: role.coreRole, version: version, bundle: bundle)
            g2InstallEpoch &+= 1
            captureG2VerificationPeers()
        }
    }

    /// Installs through a fresh firmware-profile link after releasing the session link.
    public func startG2FirmwareInstall(role: DeviceRole, deviceId: String, version: String, bundle: Data) {
        execute {
            try updateClock()
            try session.startG2FirmwareInstall(role: role.coreRole, deviceId: deviceId, version: version, bundle: bundle)
            g2InstallEpoch &+= 1
            captureG2VerificationPeers()
        }
    }

    public func sendG2(role: DeviceRole, service: UInt8, payload: Data, syncBoth: Bool = false) {
        execute { try session.sendG2(role: role.coreRole, service: service, payload: payload, syncBoth: syncBoth) }
    }

    public func sendR1(module: UInt8, command: UInt8, subcommand: UInt8, payload: Data, status: UInt8 = 0) {
        execute { try session.sendR1(module: module, command: command, subcommand: subcommand, payload: payload, status: status) }
    }

    private func captureG2VerificationPeers() {
        g2VerificationPeers = Dictionary(uniqueKeysWithValues: snapshot.links.compactMap { link in
            guard link.role != .r1, link.phase == .ready, !link.deviceId.isEmpty else { return nil }
            return (DeviceRole(coreRole: link.role), link.deviceId)
        })
    }

    /// Reconnects the same lenses after a completed dedicated install and waits for
    /// the SDK's fresh, correlated firmware version readback.
    public func reconnectG2AndVerifyInstallation(timeout: TimeInterval = 240) async throws {
        guard snapshot.g2OtaPhase == "Complete", snapshot.g2Installation != nil else {
            throw TransportError.bridge(code: "FIRMWARE_NOT_COMPLETE", message: "The firmware transfer has not completed.")
        }
        if snapshot.g2Installation?.status == .confirmed { return }
        guard !verifyingG2Installation else { throw TransportError.operationInProgress }
        verifyingG2Installation = true
        defer { verifyingG2Installation = false }
        let expectedEpoch = g2InstallEpoch
        await waitForTransportIdle()
        func checkCurrentInstall() throws {
            try Task.checkCancellation()
            guard g2InstallEpoch == expectedEpoch, snapshot.g2OtaPhase == "Complete", snapshot.g2Installation != nil else {
                throw TransportError.bridge(code: "FIRMWARE_VERIFY_CANCELLED", message: "Firmware verification was cancelled.")
            }
        }
        try checkCurrentInstall()
        let deadline = ProcessInfo.processInfo.systemUptime + max(timeout, 0)
        // The left target must be ready before the right settings report can verify a left-lens update.
        for role in [DeviceRole.left, .right] {
            try checkCurrentInstall()
            guard let peer = g2VerificationPeers[role] else {
                if role == .left { continue }
                throw TransportError.bridge(code: "FIRMWARE_PEER_UNAVAILABLE", message: "The original right lens is unavailable for version verification.")
            }
            guard let link = snapshot.links.first(where: { $0.role == role.coreRole }),
                  link.deviceId == peer,
                  let found = snapshot.devices.first(where: { $0.role == role.coreRole && $0.deviceId == peer }) else {
                throw TransportError.bridge(code: "FIRMWARE_PEER_CHANGED", message: "The selected lens changed before version verification.")
            }
            if role == .right && link.phase == .ready {
                // A retry must obtain a new settings report, not reuse an earlier readback.
                disconnect(role)
                await waitForTransportIdle()
                try checkCurrentInstall()
            }
            if !snapshot.links.contains(where: { $0.role == role.coreRole && $0.phase == .ready }) {
                connect(Device(id: found.deviceId, name: found.name, role: role, rssi: Int(found.rssi)))
                if let error { throw TransportError.bridge(code: "FIRMWARE_RECONNECT_FAILED", message: error) }
            }
            while ProcessInfo.processInfo.systemUptime < deadline {
                try checkCurrentInstall()
                guard let current = snapshot.links.first(where: { $0.role == role.coreRole }) else { break }
                if current.phase == .ready { break }
                if current.phase == .failed { throw TransportError.bridge(code: "FIRMWARE_RECONNECT_FAILED", message: current.error ?? "Could not reconnect the original lens.") }
                try await Task.sleep(nanoseconds: 100_000_000)
            }
            guard snapshot.links.contains(where: { $0.role == role.coreRole && $0.phase == .ready }) else {
                throw TransportError.bridge(code: "FIRMWARE_RECONNECT_TIMEOUT", message: "Timed out reconnecting the original lens.")
            }
        }
        while ProcessInfo.processInfo.systemUptime < deadline {
            try checkCurrentInstall()
            switch snapshot.g2Installation?.status {
            case .confirmed: return
            case .mismatch: throw TransportError.bridge(code: "FIRMWARE_VERSION_MISMATCH", message: "The installed version does not match the requested version.")
            case .unavailable: throw TransportError.bridge(code: "FIRMWARE_VERSION_UNAVAILABLE", message: "The glasses did not report an installed version.")
            case .accepted, .none: break
            }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        throw TransportError.bridge(code: "FIRMWARE_VERIFY_TIMEOUT", message: "The installed version could not be confirmed.")
    }

    public func close() async {
        closed = true
        cancelTimer = nil
        clock.close()
        session.shutdown()
        for (_, entry) in connections { try? await transport.disconnect(entry.connection) }
        connections.removeAll()
        discoveredGatt.removeAll()
        await transport.close()
        transport.onEvent = nil
        publishSnapshot()
    }

    private func updateClock() throws {
        let now = Date()
        let offsets = Self.clockOffsets(at: now, timeZone: .current)
        try session.setClockWithSleepOffset(unixSec: Int64(now.timeIntervalSince1970), offsetMinutes: offsets.current, sleepOffsetMinutes: offsets.sleep)
    }

    static func clockOffsets(at date: Date, timeZone: TimeZone) -> (current: Int32, sleep: Int32) {
        (Int32(timeZone.secondsFromGMT(for: date) / 60),
         Int32(timeZone.secondsFromGMT(for: date.addingTimeInterval(-8 * 60 * 60)) / 60))
    }

    /// Advances the session to the present, so that the next step and the session's timers see the same time.
    private func advance() {
        let now = clock.now()
        guard !closed, now >= timerHeldUntil else { return }
        do { try session.tick(nowMs: now) } catch {
            timerHeldUntil = now + 1_000
            self.error = error.localizedDescription
        }
    }

    /// Waits for the session's next deadline instead of asking for it at a fixed interval.
    private func waitForDeadline() {
        cancelTimer?()
        cancelTimer = nil
        guard !closed, let next = session.nextDeadlineMs() else { return }
        cancelTimer = clock.schedule(at: max(next, timerHeldUntil)) { [weak self] in
            guard let self, !self.closed else { return }
            self.advance()
            let updated = self.session.snapshot()
            if updated.g2OtaPhase == "Failed" && self.snapshot.g2OtaPhase != "Failed" { self.markLifecycle("ota_failed") }
            self.publishSnapshot(updated)
            self.schedulePump()
        }
    }

    private func followDevices() {
        if let transport = transport as? any DeviceClockTransport { clock.attach(transport) }
    }

    private func reportEnvironment(_ status: BluetoothStatus) {
        bluetooth = status
        let firmware: Bool? = transport is any UnavailableTransport ? nil : transport is any DeviceClockTransport
        try? session.reportEnvironment(environment: TransportEnvironment(backend: firmware.map { $0 ? .renode : .hardware }, executesFirmware: firmware, bluetooth: status))
    }

    private func checkBluetooth() {
        guard let ready = (transport as? any BluetoothAccessTransport)?.bluetoothReady else { return }
        reportEnvironment(ready ? .ready : .blocked)
    }

    /// Reads the phone's Bluetooth access again, for example after the user changed it in Settings.
    public func refreshBluetoothAccess() { execute { checkBluetooth() } }

    /// What a support report needs to know about the session. Never contains payloads or credentials.
    public var sessionReport: SessionReport { session.sessionReport() }

    /// Values that must never appear in an error, a log or a report. The emulator's pairing code is always one of them.
    public func setRedactedSecrets(_ secrets: [String]) throws {
        try session.setRedactedSecrets(secrets: ownSecrets + secrets.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })
    }

    /// The ring that a firmware update of `peer` would go to, named by ID or address; a blank value selects the
    /// known ring. Call it before `R1FirmwareUpdater`: a refusal is a `TransportError.bridge` with a stable code,
    /// such as `device_not_found`, `wrong_device_role` or `r1_image_unavailable`, and leaves the ring's link alone.
    public func r1FirmwareTarget(_ peer: String = "") throws -> String {
        do { return try session.r1FirmwareTarget(address: peer) } catch let refusal as SdkError {
            // The session has recorded the refusal.
            showFirmwareReport()
            let detail: String
            switch refusal {
            case .InvalidInput(let value), .InvalidState(let value): detail = value
            case .Closed: throw TransportError.bridge(code: "transport_disposed", message: "Session is closed")
            default: throw refusal
            }
            guard let end = detail.range(of: ": ") else { throw TransportError.bridge(code: "r1_dfu_failed", message: detail) }
            throw TransportError.bridge(code: String(detail[..<end.lowerBound]), message: String(detail[end.upperBound...]))
        }
    }

    private func execute(_ action: () throws -> Void) {
        advance()
        do { try action(); error = nil }
        catch { self.error = error.localizedDescription }
        publishSnapshot()
        schedulePump()
    }

    private func schedulePump() {
        waitForDeadline()
        if pumping { needsPump = true; return }
        pumping = true
        Task { pump() }
    }

    // Lets integration tests establish that queued transport writes completed;
    // this does not claim the firmware acknowledged the operation.
    func waitForTransportIdle() async { await waitForIdle(nil) }

    private func isIdle(_ lane: Lane?) -> Bool {
        if pumping { return false }
        guard let lane else { return lanes.values.allSatisfy(\.isIdle) }
        return lanes[lane]?.isIdle ?? true
    }

    private func waitForIdle(_ lane: Lane?) async {
        if !isIdle(lane) { await withCheckedContinuation { idleWaiters.append((lane, $0)) } }
    }

    /// Hands the session's effects to their lanes and publishes what the session has to say.
    private func pump() {
        pumping = true
        repeat {
            needsPump = false
            for effect in session.drainEffects() { enqueue(effect) }
            publishSnapshot()
            updateDiagnostics()
            let incoming = session.drainEvents()
            if !incoming.isEmpty {
                incoming.forEach { onProtocolEvent?($0) }
                events.append(contentsOf: incoming)
                if events.count > 500 { events.removeFirst(events.count - 500) }
            }
            waitForDeadline()
        } while needsPump
        pumping = false
        // The session drops queued writes when their link ends.
        let live = Set(lanes.values.flatMap { $0.queued.map(\.effectId) + [$0.running?.effectId].compactMap { $0 } })
        for effectID in rawWaiters.keys where !live.contains(effectID) { finishRaw(effectID, .failure(TransportError.connectionClosed)) }
        let ready = idleWaiters.filter { isIdle($0.lane) }
        idleWaiters.removeAll { isIdle($0.lane) }
        ready.forEach { $0.done.resume() }
    }

    private func enqueue(_ effect: TransportEffect) {
        let lane = effect.role.map { Lane.role(DeviceRole(coreRole: $0)) } ?? .scan
        if effect.kind == .disconnect, let role = effect.role { dropQueued(DeviceRole(coreRole: role), generation: effect.generation) }
        if lanes[lane] != nil { lanes[lane]?.queued.append(effect); return }
        lanes[lane] = LaneWork(queued: [effect])
        Task { await run(lane) }
    }

    private func run(_ lane: Lane) async {
        while lanes[lane]?.queued.isEmpty == false {
            let effect = lanes[lane]!.queued.removeFirst()
            lanes[lane]?.running = effect
            await apply(effect)
            lanes[lane]?.running = nil
            pump()
        }
        lanes[lane] = nil
    }

    /// Subscriptions and writes that have not started belong to a link that is ending.
    private func dropQueued(_ role: DeviceRole, generation: UInt64) {
        lanes[.role(role)]?.queued.removeAll { effect in
            guard effect.generation == generation, effect.kind == .subscribe || effect.kind == .write else { return false }
            finishRaw(effect.effectId, .failure(TransportError.connectionClosed))
            return true
        }
    }

    private func finishRaw(_ effectID: UInt64, _ result: Result<Void, Error>) {
        rawWaiters.removeValue(forKey: effectID)?.done.resume(with: result)
    }

    /// The session drops what was still queued for a link that closed.
    private func failRaw(_ role: DeviceRole) {
        for (effectID, waiter) in rawWaiters where waiter.role == role { finishRaw(effectID, .failure(TransportError.connectionClosed)) }
    }

    private static func sanitizedDiagnostic(_ entry: SessionDiagnostic) -> SessionDiagnostic {
        SessionDiagnostic(label: entry.label, role: entry.role, generation: entry.generation,
                          hex: "[redacted]", byteCount: entry.byteCount, fragmentCount: entry.fragmentCount)
    }

    private func updateDiagnostics() {
        let current = session.sessionDiagnostics().map(Self.sanitizedDiagnostic)
        let maxOverlap = min(observedDiagnostics.count, current.count)
        let overlap = (0...maxOverlap).reversed().first { count in
            Array(observedDiagnostics.suffix(count)) == Array(current.prefix(count))
        } ?? 0
        if overlap < current.count {
            diagnostics.append(contentsOf: current.dropFirst(overlap))
            if diagnostics.count > 128 { diagnostics.removeFirst(diagnostics.count - 128) }
        }
        observedDiagnostics = current
    }

    private func reportVerifiedModeledCapability() throws {
        guard let emulator = transport as? EmulatorTransport, emulator.verifiedFirmwareMetadata else { return }
        let supported = emulator.capabilities.modeledRingBinding
        guard modeledCapabilityReported != supported else { return }
        try session.setModeledRingBindingSupported(supported: supported)
        modeledCapabilityReported = supported
    }

    private func apply(_ effect: TransportEffect) async {
        let role = effect.role.map(DeviceRole.init(coreRole:))
        do {
            switch effect.kind {
            case .startScan:
                defer { checkBluetooth() }
                try await transport.startScan()
            case .stopScan:
                try await transport.stopScan()
            case .connect:
                guard let role else { throw TransportError.invalidResponse }
                let device = Device(id: effect.deviceId, name: role.title, role: role)
                // A link that failed without a loss is still open, and Bluetooth refuses a second one to the same device.
                if let old = connections[role], old.generation != effect.generation {
                    connections.removeValue(forKey: role)
                    discoveredGatt.removeValue(forKey: role)
                    failRaw(role)
                    try? await transport.disconnect(old.connection)
                }
                let connection: GattConnection
                if effect.firmwareProfile {
                    guard let discovery = transport as? any GattDiscoveryTransport else { throw TransportError.deviceUnavailable }
                    connection = try await discovery.connectFirmware(device)
                } else {
                    connection = try await transport.connect(device)
                }
                connections[role] = (connection, effect.generation)
                if let inventory = transport as? any GattInventoryTransport {
                    discoveredGatt[role] = try? inventory.characteristicInventory(connection)
                } else { discoveredGatt.removeValue(forKey: role) }
                try reportVerifiedModeledCapability()
                followDevices()
                if bluetooth != .ready { checkBluetooth() }
                advance()
                try session.reportConnected(role: role.coreRole, generation: effect.generation, mtu: UInt16(clamping: connection.mtu))
                if let services = discoveredGatt[role] {
                    try session.reportDiscoveredGatt(role: role.coreRole, generation: effect.generation, services: services
                        .map { DiscoveredGattService(uuid: $0.key, characteristics: $0.value) }.sorted { $0.uuid < $1.uuid })
                }
                if role != .ring {
                    let capability: (supported: Bool, batch: Bool)
                    if let emulator = transport as? EmulatorTransport {
                        capability = try emulator.otaCapability(connection)
                    } else if let bluetooth = transport as? BluetoothTransport {
                        let prefix = "00002760-08c2-11e1-9073-0e8ac72e"
                        let pairs = [("0001", "1001"), ("0002", "1001"), ("5401", "5450"), ("5402", "5450")]
                        capability = (try pairs.allSatisfy { try bluetooth.hasCharacteristic(connection, characteristic: prefix + $0.0, service: prefix + $0.1) }, false)
                    } else { capability = (false, false) }
                    try session.reportG2OtaCapability(role: role.coreRole, generation: effect.generation, supported: capability.supported, batch: capability.batch)
                }
            case .disconnect:
                guard let role, let entry = connections[role], entry.generation == effect.generation else {
                    if effect.firmwareProfile { throw TransportError.connectionClosed }
                    break
                }
                connections.removeValue(forKey: role)
                discoveredGatt.removeValue(forKey: role)
                failRaw(role)
                try await transport.disconnect(entry.connection)
                if effect.firmwareProfile { try session.reportG2FirmwareRelease(effectId: effect.effectId, error: nil) }
            case .subscribe:
                guard let role, let entry = connections[role], entry.generation == effect.generation else { throw TransportError.connectionClosed }
                try await transport.subscribe(entry.connection, characteristic: effect.characteristic, enabled: true)
                advance()
                try session.reportSubscribed(role: role.coreRole, generation: effect.generation, error: nil)
            case .write:
                guard let role, let entry = connections[role], entry.generation == effect.generation else { throw TransportError.connectionClosed }
                if rawWaiters[effect.effectId] != nil { _ = session.markRawEffectSubmitted(effectId: effect.effectId, generation: effect.generation) }
                if effect.otaBlock {
                    guard let emulator = transport as? EmulatorTransport, effect.characteristic.lowercased() == "00002760-08c2-11e1-9073-0e8ac72e0001", !effect.withResponse else { throw TransportError.invalidResponse }
                    try await emulator.writeOtaBlock(entry.connection, data: effect.data)
                } else {
                    try await transport.write(entry.connection, characteristic: effect.characteristic, data: effect.data, withResponse: effect.withResponse)
                }
                advance()
                try session.reportEffectResult(effectId: effect.effectId, generation: effect.generation, error: nil)
                finishRaw(effect.effectId, .success(()))
            case .bond:
                guard let role else { throw TransportError.invalidResponse }
                try session.reportBonded(role: role.coreRole, generation: effect.generation, error: "iOS manages Bluetooth pairing and does not expose bond controls.")
            case .unbond:
                guard let role else { throw TransportError.invalidResponse }
                try session.reportUnbonded(role: role.coreRole, generation: effect.generation, error: "Remove the pairing in iOS Bluetooth settings.")
            }
        } catch {
            let failure = safeTransportFailure(error)
            advance()
            self.error = failure.message
            if effect.kind == .write { markLifecycle("write_failed"); finishRaw(effect.effectId, .failure(error)) }
            if effect.kind == .disconnect, let role { releaseFailures[role] = failure.message }
            if effect.kind == .startScan { try? session.reportScanFailed(detail: failure.code) }
            if effect.kind == .disconnect && effect.firmwareProfile {
                try? session.reportG2FirmwareRelease(effectId: effect.effectId, error: failure.code)
            }
            if let role {
                switch effect.kind {
                case .connect:
                    if let entry = connections[role], entry.generation == effect.generation {
                        connections.removeValue(forKey: role)
                        discoveredGatt.removeValue(forKey: role)
                        try? await transport.disconnect(entry.connection)
                    }
                    try? session.reportDisconnected(role: role.coreRole, generation: effect.generation, error: failure.code)
                case .subscribe:
                    try? session.reportSubscribed(role: role.coreRole, generation: effect.generation, error: failure.code)
                case .write:
                    try? session.reportEffectResult(effectId: effect.effectId, generation: effect.generation, error: failure.code)
                default: break
                }
                let failed = session.snapshot().links.contains { $0.role == role.coreRole && $0.generation == effect.generation && $0.phase == .failed }
                if failed { dropQueued(role, generation: effect.generation) }
            }
        }
    }

    private func handle(_ event: TransportEvent) {
        advance()
        do {
            switch event {
            case .device(let device):
                try reportVerifiedModeledCapability()
                try session.reportDiscovered(role: device.role.coreRole, deviceId: device.id, name: device.name, rssi: Int32(clamping: device.rssi ?? 0))
                if let address = device.address {
                    try session.reportDeviceAddress(role: device.role.coreRole, deviceId: device.id, address: address)
                }
            case .notification(let id, let characteristic, let value, _):
                guard let (role, entry) = connections.first(where: { $0.value.connection.id == id }) else { return }
                try session.receiveNotification(role: role.coreRole, generation: entry.generation, characteristic: characteristic, data: value, nowMs: clock.now())
            case .disconnected(let id, let reason, let retryable):
                markLifecycle("transport_disconnected")
                guard let (role, entry) = connections.first(where: { $0.value.connection.id == id }) else { return }
                connections.removeValue(forKey: role)
                discoveredGatt.removeValue(forKey: role)
                dropQueued(role, generation: entry.generation)
                failRaw(role)
                try session.reportTransportLost(role: role.coreRole, generation: entry.generation, detail: safeTransportDisconnect(reason), retryable: retryable)
            }
        } catch { self.error = error.localizedDescription }
        publishSnapshot()
        schedulePump()
    }
}

public extension DeviceRole {
    var coreRole: EvenRealitiesCore.DeviceRole {
        switch self {
        case .right: .g2Right
        case .left: .g2Left
        case .ring: .r1
        }
    }

    init(coreRole: EvenRealitiesCore.DeviceRole) {
        switch coreRole {
        case .g2Right: self = .right
        case .g2Left: self = .left
        case .r1: self = .ring
        }
    }
}

/// Cancellation is forwarded to Rust even while the async result is pending.
func awaitSettingTicket(_ ticket: any SettingTicketProtocol) async throws -> SettingAcknowledgement {
    let acknowledgement = try await withTaskCancellationHandler {
        try await ticket.awaitResult()
    } onCancel: {
        ticket.cancel()
    }
    try Task.checkCancellation()
    return acknowledgement
}
