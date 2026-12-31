import Foundation
import XCTest
@testable import EvenRealities

final class SettingTicketTests: XCTestCase {
    func testAwaitReturnsIndividualAcknowledgement() async throws {
        let ticket = TestSettingTicket()
        let result = try await awaitSettingTicket(ticket)
        XCTAssertTrue(result.ok)
        XCTAssertEqual(result.label, "G2_BRIGHTNESS_TX")
        XCTAssertFalse(ticket.wasCancelled)
    }

    func testCancellationPropagatesToTicket() async throws {
        let ticket = TestSettingTicket(); ticket.delay = true
        let task = Task { try await awaitSettingTicket(ticket) }
        await Task.yield()
        task.cancel()
        do { _ = try await task.value; XCTFail("Cancelled ticket returned a success") }
        catch is CancellationError {}
        XCTAssertTrue(ticket.wasCancelled)
    }
}

private final class TestSettingTicket: SettingTicketProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    var delay = false
    var wasCancelled: Bool { lock.lock(); defer { lock.unlock() }; return cancelled }
    func cancel() { lock.lock(); defer { lock.unlock() }; cancelled = true }
    func awaitResult() async throws -> SettingAcknowledgement {
        if delay { try await Task.sleep(nanoseconds: 10_000_000_000) }
        return SettingAcknowledgement(label: "G2_BRIGHTNESS_TX", ok: true, receiveFlag: nil, error: nil)
    }
}
