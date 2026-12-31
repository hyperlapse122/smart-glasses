#if os(macOS)
import Foundation
import XCTest
import EvenRealities

@MainActor
final class LiveR1FirmwareUpdaterTests: XCTestCase {
    func testR1ButtonlessAndFullFirmwareTransfer() async throws {
        let environment = ProcessInfo.processInfo.environment
        guard environment["EVEN_R1_FIRMWARE_TEST"] == "1", let executable = environment["EVEN_TEST_HOST"] else {
            throw XCTSkip("Set EVEN_R1_FIRMWARE_TEST=1 and EVEN_TEST_HOST to run the licensed firmware test.")
        }
        let cache = URL(fileURLWithPath: environment["EVEN_FIRMWARE_CACHE"] ?? NSHomeDirectory() + "/.cache/odd-realities/firmware")
        let folder = cache.appendingPathComponent("r1/2.5.1.0007")
        let initURL = folder.appendingPathComponent("application.dat")
        let appURL = folder.appendingPathComponent("application.bin")
        guard FileManager.default.fileExists(atPath: initURL.path), FileManager.default.fileExists(atPath: appURL.path) else {
            throw XCTSkip("Pinned R1 application and signed init packet are not available locally.")
        }
        let process = Process(); process.executableURL = URL(fileURLWithPath: executable)
        // The ring runs the newest release of the host, and its bootloader refuses an older one. The host can be another computer, where this cache's paths do not exist.
        process.environment = environment.merging(["EVEN_FIRMWARE_CACHE": cache.path]) { $1 }
        if let evidence = environment["EVEN_R1_EVIDENCE"], !evidence.isEmpty { process.arguments = ["--evidence-file", evidence] }
        let output = Pipe(); process.standardOutput = output; process.standardError = FileHandle.nullDevice
        try process.run()
        defer { if process.isRunning { process.terminate(); process.waitUntilExit() } }
        var line = Data()
        while line.count < 65_536 {
            let byte = output.fileHandleForReading.readData(ofLength: 1)
            guard !byte.isEmpty else { throw NSError(domain: "FirmwareTestHost", code: 1) }
            if byte[0] == 10 { break }; line.append(byte)
        }
        struct Startup: Decodable { let url: URL; let token: String }
        let startup = try JSONDecoder().decode(Startup.self, from: line)
        let transport = try EmulatorTransport(url: startup.url, token: startup.token)
        let updater = R1FirmwareUpdater(transport: transport, releaseSession: {})
        var phases: [String] = []
        var lastProgress: R1DfuProgress?
        updater.onStatus = { status in
            if let entry = status.entry { phases.append("entry:\(entry.phase)") }
            if let transfer = status.transfer { phases.append("transfer:\(transfer.phase)"); lastProgress = transfer }
        }
        do {
            try await updater.update(peer: "r1", version: "2.5.1.0007", initPacket: Data(contentsOf: initURL), application: Data(contentsOf: appURL), emulated: true)
        } catch {
            XCTFail("R1 firmware update failed: \(error.localizedDescription); last progress: \(String(describing: lastProgress))")
            return
        }
        XCTAssertTrue(phases.contains("entry:ready"))
        XCTAssertTrue(phases.contains("transfer:complete"))
    }
}
#endif
