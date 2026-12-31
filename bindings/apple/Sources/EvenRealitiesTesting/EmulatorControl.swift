import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// A JSON value accepted and returned by the firmware emulator's command API.
public enum JSONValue: Codable, Equatable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    public init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() { self = .null }
        else if let value = try? container.decode(Bool.self) { self = .bool(value) }
        else if let value = try? container.decode(Double.self) { self = .number(value) }
        else if let value = try? container.decode(String.self) { self = .string(value) }
        else if let value = try? container.decode([JSONValue].self) { self = .array(value) }
        else { self = .object(try container.decode([String: JSONValue].self)) }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .null: try container.encodeNil()
        case .bool(let value): try container.encode(value)
        case .number(let value): try container.encode(value)
        case .string(let value): try container.encode(value)
        case .array(let value): try container.encode(value)
        case .object(let value): try container.encode(value)
        }
    }
}

public struct EmulatorControlError: LocalizedError {
    public let status: Int
    public let body: String
    public var errorDescription: String? { "Emulator control failed (\(status)): \(body)" }
}

/// Controls the same host session used by the application's GATT bridge.
public struct EmulatorControl: Sendable {
    private let url: URL
    private let token: String

    public init(url: URL, token: String) {
        self.url = url
        self.token = token
    }

    public func command(_ method: String, params: [String: JSONValue] = [:]) async throws -> JSONValue {
        var request = URLRequest(url: url.appendingPathComponent("command"))
        request.httpMethod = "POST"
        // A reset starts the firmware again, which takes more than a minute on a busy computer.
        request.timeoutInterval = 300
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONEncoder().encode(Request(method: method, params: params))
        let (data, response) = try await URLSession.shared.data(for: request)
        guard let response = response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
        guard (200..<300).contains(response.statusCode) else {
            throw EmulatorControlError(status: response.statusCode, body: String(decoding: data, as: UTF8.self))
        }
        return try JSONDecoder().decode(JSONValue.self, from: data)
    }

    private struct Request: Encodable {
        let method: String
        let params: [String: JSONValue]
    }
}
