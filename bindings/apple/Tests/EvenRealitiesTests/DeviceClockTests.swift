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

@MainActor
final class DeviceClockTests: XCTestCase {
    func testRunsDueTimersInOrderAndSkipsOneThatAnEarlierOneCleared() {
        let clock = DeviceClock(host: ManualPhone())
        clock.follow(0)
        var ran: [String] = []
        let cancelLater = clock.schedule(at: 30) { ran.append("later") }
        _ = clock.schedule(at: 10) { ran.append("sooner"); cancelLater() }
        _ = clock.schedule(at: 40) { ran.append("last") }
        clock.follow(9)
        XCTAssertEqual(ran, [])
        clock.follow(40)
        XCTAssertEqual(ran, ["sooner", "last"])
        XCTAssertNil(clock.untilNextMs)
    }

    func testKeepsTheTimeATimerHadLeftWhenTheSourceChanges() {
        let phone = ManualPhone()
        let clock = DeviceClock(host: phone)
        var done = 0
        _ = clock.schedule(at: 100) { done += 1 }
        phone.advance(40)
        let before = clock.now()
        clock.follow(7_000)
        XCTAssertEqual(clock.now(), before)
        phone.advance(10_000)
        clock.follow(7_050)
        XCTAssertEqual(clock.untilNextMs, 10)
        clock.unfollow()
        phone.advance(9)
        XCTAssertEqual(done, 0)
        phone.advance(1)
        XCTAssertEqual(done, 1)
    }

    func testCancelledAndClosedSleepsEnd() async {
        let clock = DeviceClock(host: ManualPhone())
        let cancelled = Task { try await clock.sleep(until: 1_000) }
        while clock.untilNextMs == nil { await Task.yield() }
        cancelled.cancel()
        do { try await cancelled.value; XCTFail("A cancelled sleep succeeded") } catch { XCTAssertTrue(error is CancellationError) }
        XCTAssertNil(clock.untilNextMs)
        let closed = Task { try await clock.sleep(until: 1_000) }
        while clock.untilNextMs == nil { await Task.yield() }
        clock.close()
        do { try await closed.value; XCTFail("A closed clock let its sleep succeed") } catch { XCTAssertTrue(error is CancellationError) }
    }
}
