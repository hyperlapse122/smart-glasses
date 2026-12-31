import Foundation
import XCTest
import EvenRealities

final class StorageInteropTests: XCTestCase {
    func testHealthWriteFailureRetainsFrameAndRetryPersistsIt() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = try AppStorage(directory: directory.path)
        try store.initializeHealth(source: .hardware)
        try FileManager.default.removeItem(at: directory)
        try Data("not a directory".utf8).write(to: directory)
        let frame = GoMoreFrame(epochMs: 1_700_000_000_000, moduleWire: 2, cmdWire: 1, subWire: 2,
                                status: 0, metric: "heartRate", time: "12:00:00", summary: "Observed",
                                values: [GoMoreValue(key: "bpm", value: 77)], hex: "00")
        XCTAssertThrowsError(try store.appendHealth(source: .hardware, frame: frame))
        XCTAssertEqual(try store.healthCount(source: .hardware), 1)
        try FileManager.default.removeItem(at: directory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try store.initializeHealth(source: .hardware)
        let reopened = try AppStorage(directory: directory.path)
        try reopened.initializeHealth(source: .hardware)
        XCTAssertEqual(try reopened.healthFrames(source: .hardware, limit: 10).first?.metric, "heartRate")
        XCTAssertEqual(try reopened.healthCount(source: .hardware), 1)
    }
}
