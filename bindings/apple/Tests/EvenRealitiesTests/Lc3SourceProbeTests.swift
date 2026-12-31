import CryptoKit
import EvenRealities
import Foundation
import XCTest

final class Lc3SourceProbeTests: XCTestCase {
    func testPinnedPacketsPreservePcmFramesAndMetadata() throws {
        let fixtures = try Fixtures()
        let decoder = try Lc3Decoder()
        for (bytes, expected) in [
            (fixtures.packet204, fixtures.valid),
            (fixtures.packet205, fixtures.valid),
            (Data(fixtures.packet204.prefix(200)), fixtures.valid),
            (fixtures.plcPacket, fixtures.plc),
        ] {
            try decoder.reset()
            let packet = try decoder.decodePacket(frame: bytes)
            Self.assertPacket(packet, input: bytes, status: expected.decodeStatus)
            XCTAssertEqual(sha256(packet.pcm), expected.pcmSha256, "Packet length \(bytes.count)")
            for (index, hash) in expected.perFrameSha256.enumerated() {
                let start = index * 320
                XCTAssertEqual(sha256(packet.pcm.dropFirst(start).prefix(320)), hash, "Frame \(index)")
            }
        }
    }

    func testInvalidLengthsReturnCodecErrorAndPreserveDecoder() throws {
        let fixtures = try Fixtures()
        let decoder = try Lc3Decoder()
        for length in [0, 199, 203, 206, 1000] {
            var bytes = Data(fixtures.packet204.prefix(length))
            bytes.append(Data(repeating: 0, count: length - bytes.count))
            XCTAssertThrowsError(try decoder.decodePacket(frame: bytes), "Length \(length)") {
                XCTAssertEqual($0 as? AudioError, .Codec(code: 4))
            }
        }
        let packet = try decoder.decodePacket(frame: fixtures.packet204)
        Self.assertPacket(packet, input: fixtures.packet204, status: fixtures.valid.decodeStatus)
        XCTAssertEqual(sha256(packet.pcm), fixtures.valid.pcmSha256)
    }

    func testDecoderRecoversAfterConcealmentAndResetRestoresPcm() throws {
        let fixtures = try Fixtures()
        let decoder = try Lc3Decoder()
        _ = try decoder.decodePacket(frame: fixtures.packet204)
        let concealed = try decoder.decodePacket(frame: fixtures.plcPacket)
        Self.assertPacket(concealed, input: fixtures.plcPacket, status: fixtures.plc.decodeStatus)

        let recovered = try decoder.decodePacket(frame: fixtures.packet204)
        Self.assertPacket(recovered, input: fixtures.packet204, status: fixtures.valid.decodeStatus)
        try decoder.reset()
        let reset = try decoder.decodePacket(frame: fixtures.packet204)
        Self.assertPacket(reset, input: fixtures.packet204, status: fixtures.valid.decodeStatus)
        XCTAssertEqual(sha256(reset.pcm), fixtures.valid.pcmSha256)
    }

    func testStoppedStreamRejectsPacketsAndFreshStreamDecodes() throws {
        let fixtures = try Fixtures()
        let stream = G2MicrophoneStream()
        let initial = try XCTUnwrap(stream.processPacket(raw: fixtures.packet205)?.decoded)
        XCTAssertEqual(sha256(initial.pcm), fixtures.valid.pcmSha256)
        XCTAssertEqual(initial.sequence, 4)

        try stream.stop()
        try stream.stop()
        XCTAssertEqual(try stream.state().decoder, "closed")
        XCTAssertNil(try stream.processPacket(raw: fixtures.packet205))

        let freshStream = G2MicrophoneStream()
        let reopened = try XCTUnwrap(freshStream.processPacket(raw: fixtures.packet205)?.decoded)
        XCTAssertEqual(reopened, initial)
        XCTAssertNil(try stream.processPacket(raw: fixtures.packet205))
    }

    func testConcurrentCallsOnOneDecoderPreservePacketsAndReset() async throws {
        let fixtures = try Fixtures()
        let decoder = try Lc3Decoder()
        try await withThrowingTaskGroup(of: Void.self) { group in
            for _ in 0..<4 {
                group.addTask {
                    for _ in 0..<25 {
                        let packet = try decoder.decodePacket(frame: fixtures.packet204)
                        Self.assertPacket(packet, input: fixtures.packet204, status: fixtures.valid.decodeStatus)
                    }
                }
            }
            try await group.waitForAll()
        }

        try decoder.reset()
        XCTAssertEqual(sha256(try decoder.decode(frame: fixtures.packet204)), fixtures.valid.pcmSha256)
    }

    func testConcurrentDecodersResetIndependently() async throws {
        let fixtures = try Fixtures()
        try await withThrowingTaskGroup(of: Void.self) { group in
            for _ in 0..<4 {
                group.addTask {
                    let decoder = try Lc3Decoder()
                    for _ in 0..<25 {
                        try decoder.reset()
                        let packet = try decoder.decodePacket(frame: fixtures.packet204)
                        Self.assertPacket(packet, input: fixtures.packet204, status: fixtures.valid.decodeStatus)
                        XCTAssertEqual(sha256(packet.pcm), fixtures.valid.pcmSha256)
                    }
                }
            }
            try await group.waitForAll()
        }
    }

    private static func assertPacket(
        _ packet: MicrophonePacket, input: Data, status: [UInt8],
        file: StaticString = #filePath, line: UInt = #line
    ) {
        XCTAssertEqual(packet.raw, input, file: file, line: line)
        XCTAssertEqual(packet.stream, Data(input.prefix(200)), file: file, line: line)
        XCTAssertEqual(packet.metadata, Data(input.dropFirst(200)), file: file, line: line)
        XCTAssertEqual(packet.pcm.count, 1600, file: file, line: line)
        XCTAssertEqual(packet.frameStatus, Data(status), file: file, line: line)
        XCTAssertEqual(Int(packet.okFrames), status.filter { $0 == 0 }.count, file: file, line: line)
        XCTAssertEqual(Int(packet.plcFrames), status.filter { $0 == 1 }.count, file: file, line: line)
    }
}

private struct Fixtures {
    struct Expected: Decodable {
        let pcmSha256: String
        let perFrameSha256: [String]
        let decodeStatus: [UInt8]
    }

    private struct Input: Decodable {
        let packetBase64: Data
    }

    private struct Expectations: Decodable {
        struct Loss: Decodable {
            let packetBase64: Data
            let pcmSha256: String
            let perFrameSha256: [String]
            let decodeStatus: [UInt8]
        }

        let pcmSha256: String
        let perFrameSha256: [String]
        let decodeStatus: [UInt8]
        let plc: Loss
    }

    let packet204: Data
    let packet205: Data
    let plcPacket: Data
    let valid: Expected
    let plc: Expected

    init() throws {
        // Resolve the shared fixtures from the source file so the working directory can vary.
        let directory: URL
        if let path = ProcessInfo.processInfo.environment["EVEN_LC3_FIXTURES"] {
            directory = URL(fileURLWithPath: path, isDirectory: true)
        } else {
            let roots = sequence(first: URL(fileURLWithPath: #filePath).deletingLastPathComponent()) { path -> URL? in
                let parent = path.deletingLastPathComponent()
                return parent.path == path.path ? nil : parent
            }
            let candidates = roots.map { $0.appendingPathComponent("crates/audio/fixtures", isDirectory: true) }
            directory = try XCTUnwrap(
                candidates.first { FileManager.default.fileExists(atPath: $0.path) },
                "Cannot locate crates/audio/fixtures. Set EVEN_LC3_FIXTURES to its absolute path."
            )
        }
        let decoder = JSONDecoder()
        func load<T: Decodable>(_ type: T.Type, _ name: String) throws -> T {
            let data = try Data(contentsOf: directory.appendingPathComponent(name))
            return try decoder.decode(type, from: data)
        }
        packet204 = try load(Input.self, "valid-packet-204.json").packetBase64
        packet205 = try load(Input.self, "valid-packet-205.json").packetBase64
        let expected = try load(Expectations.self, "expected-decode.json")
        plcPacket = expected.plc.packetBase64
        valid = Expected(pcmSha256: expected.pcmSha256, perFrameSha256: expected.perFrameSha256,
                         decodeStatus: expected.decodeStatus)
        plc = Expected(pcmSha256: expected.plc.pcmSha256, perFrameSha256: expected.plc.perFrameSha256,
                       decodeStatus: expected.plc.decodeStatus)
    }
}

private func sha256(_ data: Data) -> String {
    SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
}
