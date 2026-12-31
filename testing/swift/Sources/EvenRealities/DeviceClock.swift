import Foundation

/// The time and timers of the phone.
@MainActor
protocol HostClock: AnyObject {
    func now() -> Int64
    /// Runs `action` after `delayMs`. The returned function cancels it.
    func schedule(afterMs delayMs: Int64, _ action: @escaping @MainActor () -> Void) -> () -> Void
}

/// Starts at the wall time and never goes back.
@MainActor
final class SystemClock: HostClock {
    private let start = Int64(Date().timeIntervalSince1970 * 1_000)
    private let startUptime = DispatchTime.now().uptimeNanoseconds

    func now() -> Int64 { start + Int64((DispatchTime.now().uptimeNanoseconds - startUptime) / 1_000_000) }

    func schedule(afterMs delayMs: Int64, _ action: @escaping @MainActor () -> Void) -> () -> Void {
        // Longer than any wait here, and it keeps the nanoseconds in range.
        let delay = UInt64(min(max(delayMs, 0), 86_400_000)) * 1_000_000
        let task = Task { @MainActor in
            do { try await Task.sleep(nanoseconds: delay) } catch { return }
            guard !Task.isCancelled else { return }
            action()
        }
        return { task.cancel() }
    }
}

/// The time the connected devices run on. Real devices share the phone's. An emulator can run its firmware
/// slower than that, so a wait for a device that counted phone time would end before the firmware had its turn.
@MainActor
final class DeviceClock {
    private struct Timer {
        let dueMs: Int64
        let action: @MainActor () -> Void
        var cancelHost: (() -> Void)?
    }

    /// The longest the devices run before the app looks at the time again.
    static let stepMs: Int64 = 50
    private static let retryMs: Int64 = 1_000

    private let host: any HostClock
    private var timers: [UInt64: Timer] = [:]
    private var sleepers: [UInt64: CheckedContinuation<Void, Error>] = [:]
    private var nextID: UInt64 = 0
    /// The followed emulator's reading, or nil while the phone's clock counts.
    private var followedMs: Int64?
    /// Keeps `now()` continuous when the source changes.
    private var offsetMs: Int64 = 0
    private var following: Task<Void, Never>?
    private var followingID: UInt64 = 0
    /// Why the phone's clock took over from an emulator, if it ever did.
    private(set) var fallbackReason: String?

    init(host: (any HostClock)? = nil) { self.host = host ?? SystemClock() }

    func now() -> Int64 { offsetMs + (followedMs ?? host.now()) }

    /// How long until the next timer is due, or nil without one.
    var untilNextMs: Int64? { timers.values.map(\.dueMs).min().map { max(0, $0 - now()) } }

    /// Runs `action` once this clock reaches `atMs`. The returned function cancels it.
    func schedule(at atMs: Int64, _ action: @escaping @MainActor () -> Void) -> @MainActor () -> Void {
        nextID += 1
        let id = nextID
        timers[id] = Timer(dueMs: max(atMs, now()), action: action)
        arm(id)
        return { [weak self] in self?.timers.removeValue(forKey: id)?.cancelHost?() }
    }

    /// Returns once this clock reaches `atMs`.
    func sleep(until atMs: Int64) async throws {
        nextID += 1
        let id = nextID
        var cancelTimer: (@MainActor () -> Void)?
        defer { cancelTimer?() }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                guard !Task.isCancelled else { continuation.resume(throwing: CancellationError()); return }
                sleepers[id] = continuation
                cancelTimer = schedule(at: atMs) { [weak self] in self?.sleepers.removeValue(forKey: id)?.resume(returning: ()) }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.sleepers.removeValue(forKey: id)?.resume(throwing: CancellationError()) }
        }
    }

    /// Counts an emulator's time from here on. Call it again with each new reading.
    func follow(_ timeMs: Int64) {
        if let followedMs { self.followedMs = max(followedMs, timeMs) } else {
            offsetMs = now() - timeMs
            followedMs = timeMs
            for id in timers.keys { disarm(id) }
        }
        // One pass over the timers that exist now: a callback can cancel one that is due as well, and a timer
        // that a callback adds waits for the next reading.
        for (id, timer) in timers.sorted(by: { ($0.value.dueMs, $0.key) < ($1.value.dueMs, $1.key) }) where timer.dueMs <= now() {
            timers.removeValue(forKey: id)?.action()
        }
    }

    /// Goes back to the phone's clock. Running timers keep the time they had left.
    func unfollow() {
        guard followedMs != nil else { return }
        offsetMs = now() - host.now()
        followedMs = nil
        for id in timers.keys { arm(id) }
    }

    /// Lets the devices behind `transport` run from one thing the app waits for to the next. Phone time counts
    /// while the bridge is gone or does not know the command; attach again after a new connection.
    func attach(_ transport: any DeviceClockTransport) {
        guard following == nil else { return }
        followingID &+= 1
        let id = followingID
        following = Task { [weak self, weak transport] in
            var untilMs: Int64 = 0
            while !Task.isCancelled {
                guard let transport else { return }
                let reading: Result<Int64, Error>
                do { reading = .success(try await transport.waitForDeviceTime(untilMs: untilMs)) } catch { reading = .failure(error) }
                guard let self, self.followingID == id, !Task.isCancelled else { return }
                switch reading {
                case .success(let time):
                    self.follow(time)
                    // The work that this reading started has to reach the bridge before the devices go on.
                    for _ in 0..<8 { await Task.yield() }
                    guard self.followingID == id, !Task.isCancelled else { return }
                    let step = min(max(self.untilNextMs ?? Self.stepMs, 1), Self.stepMs)
                    untilMs = min(time, Int64.max - step) + step
                case .failure(let error):
                    self.unfollow()
                    var code = ""
                    if case TransportError.bridge(let value, _) = error { code = value }
                    if case TransportError.connectionClosed = error { code = "connection_closed" }
                    // This bridge leaves the devices on phone time.
                    self.fallbackReason = code == "UNKNOWN_COMMAND" ? "unsupported" : "transport_error"
                    if ["UNKNOWN_COMMAND", "connection_closed", "transport_disposed"].contains(code) { self.following = nil; return }
                    do { try await Task.sleep(nanoseconds: UInt64(Self.retryMs) * 1_000_000) } catch { return }
                    untilMs = 0
                }
            }
        }
    }

    /// Drops every timer without running it and stops following a bridge.
    func close() {
        followingID &+= 1
        following?.cancel()
        following = nil
        for timer in timers.values { timer.cancelHost?() }
        timers.removeAll()
        let waiting = sleepers.values
        sleepers.removeAll()
        for sleeper in waiting { sleeper.resume(throwing: CancellationError()) }
    }

    private func arm(_ id: UInt64) {
        guard followedMs == nil, let timer = timers[id] else { return }
        timers[id]?.cancelHost = host.schedule(afterMs: max(0, timer.dueMs - now())) { [weak self] in
            self?.timers.removeValue(forKey: id)?.action()
        }
    }

    private func disarm(_ id: UInt64) {
        timers[id]?.cancelHost?()
        timers[id]?.cancelHost = nil
    }
}
