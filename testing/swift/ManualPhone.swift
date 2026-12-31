import XCTest
@testable import EvenRealities

/// A phone whose time only passes when the test says so.
@MainActor
final class ManualPhone: HostClock {
    private(set) var time: Int64
    private var tasks: [Int: (due: Int64, action: @MainActor () -> Void)] = [:]
    private var nextID = 0

    init(time: Int64 = 0) { self.time = time }
    var waits: [Int64] { tasks.values.map(\.due).sorted() }
    func now() -> Int64 { time }
    func schedule(afterMs delayMs: Int64, _ action: @escaping @MainActor () -> Void) -> () -> Void {
        nextID += 1
        let id = nextID
        tasks[id] = (time + delayMs, action)
        return { MainActor.assumeIsolated { _ = self.tasks.removeValue(forKey: id) } }
    }
    func advance(_ delta: Int64) {
        let end = time + delta
        while let next = tasks.filter({ $0.value.due <= end }).min(by: { ($0.value.due, $0.key) < ($1.value.due, $1.key) }) {
            time = max(time, next.value.due)
            tasks.removeValue(forKey: next.key)
            next.value.action()
        }
        time = end
    }
}
