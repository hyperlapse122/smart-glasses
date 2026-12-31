import Foundation
import EvenTesting
import EvenRealitiesTesting

public typealias BridgeOptions = EvenTesting.BridgeOptions
public typealias BridgeClock = EvenTesting.BridgeClock

public struct BridgeInfo: Decodable, Sendable {
    public struct Metadata: Decodable, Sendable {
        public let backend: String
        public let executesFirmware: Bool
        public let g2LeftMic: Bool?
    }

    public struct MDNS: Decodable, Sendable {
        public let type: String
        public let instance: String?
    }

    public let url: URL
    public let token: String
    public let port: UInt16
    public let pairingCode: String
    public let bind: String
    public let lanUrls: [URL]?
    public let mdns: MDNS?
    public let emulator: Metadata
    public let controlUrl: URL
    public let controlToken: String

    public var control: EmulatorControl { EmulatorControl(url: controlUrl, token: controlToken) }
}

public struct BridgeEvidence: Decodable, Sendable {
    public let url: URL
    public let port: UInt16
    public let emulator: BridgeInfo.Metadata
    public let status: [String: JSONValue]
    public let snapshot: [String: JSONValue]
    public let lastEventSeq: UInt64
    public let events: [[String: JSONValue]]
    public let commands: [[String: JSONValue]]
}

/// Owns one Renode session. Always call close, including when a test fails.
public final class EmulatorFixture {
    private let emulator: Emulator
    private var closed = false

    public init(config: [String: JSONValue] = [:]) throws {
        let data = try JSONEncoder().encode(config)
        guard let json = String(data: data, encoding: .utf8) else { throw CocoaError(.coderInvalidValue) }
        emulator = try Emulator(configJson: json)
    }

    public func command(_ method: String, params: [String: JSONValue] = [:]) throws -> JSONValue {
        let data = try JSONEncoder().encode(params)
        guard let json = String(data: data, encoding: .utf8) else { throw CocoaError(.coderInvalidValue) }
        let response = try emulator.command(method: method, paramsJson: json)
        return try JSONDecoder().decode(JSONValue.self, from: Data(response.utf8))
    }

    public func startBridge() throws -> BridgeInfo {
        let result = try emulator.startBridge()
        return try JSONDecoder().decode(BridgeInfo.self, from: Data(result.utf8))
    }

    public func startBridge(options: BridgeOptions) throws -> BridgeInfo {
        let result = try emulator.startBridgeWithOptions(options: options)
        return try JSONDecoder().decode(BridgeInfo.self, from: Data(result.utf8))
    }

    public func bridgeService() throws { try emulator.bridgeService() }

    public func driveClock(untilMs: Int64?) throws -> Int64 {
        try emulator.driveClock(untilMs: untilMs)
    }

    public func bridgeCommands() throws -> [[String: JSONValue]] {
        let result = try emulator.bridgeCommands()
        return try JSONDecoder().decode([[String: JSONValue]].self, from: Data(result.utf8))
    }

    public func bridgeEvidence(since: UInt64 = 0, maxEvents: UInt32? = nil) throws -> BridgeEvidence {
        let result = try emulator.bridgeEvidence(since: since, maxEvents: maxEvents)
        return try JSONDecoder().decode(BridgeEvidence.self, from: Data(result.utf8))
    }

    public func stopBridge() { emulator.stopBridge() }

    public func close() {
        guard !closed else { return }
        closed = true
        emulator.shutdown()
    }

    deinit { close() }
}

public func withEmulator<Result>(config: [String: JSONValue] = [:], _ body: (EmulatorFixture) throws -> Result) throws -> Result {
    let emulator = try EmulatorFixture(config: config)
    defer { emulator.close() }
    return try body(emulator)
}

public func withAsyncEmulator<Result>(config: [String: JSONValue] = [:], _ body: (EmulatorFixture) async throws -> Result) async throws -> Result {
    let emulator = try EmulatorFixture(config: config)
    defer { emulator.close() }
    return try await body(emulator)
}
