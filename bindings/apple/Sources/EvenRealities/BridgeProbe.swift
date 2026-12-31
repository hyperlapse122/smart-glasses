import Foundation
import EvenRealitiesCore

/// Verifies one bridge without keeping a socket or exposing its credential.
@MainActor
public enum BridgeProbe {
    public static func verify(url: String, token: String, timeoutNanoseconds: UInt64 = 15_000_000_000) async throws {
        let probe = EmulatorBridgeProbe()
        guard let first = probe.start(url: url, token: token) else { throw TransportError.invalidResponse }
        guard case let .open(address, authorization) = first, let endpoint = URL(string: address) else {
            if case let .complete(.rejected(message)) = first { throw TransportError.bridge(code: "PROBE_FAILED", message: message) }
            throw TransportError.invalidResponse
        }
        var request = URLRequest(url: endpoint)
        request.setValue(authorization, forHTTPHeaderField: "Authorization")
        let socket = URLSession.shared.webSocketTask(with: request)
        socket.resume()
        let timeout = Task { try? await Task.sleep(nanoseconds: timeoutNanoseconds); if !Task.isCancelled { socket.cancel(with: .goingAway, reason: nil) } }
        defer { timeout.cancel(); socket.cancel(with: .goingAway, reason: nil) }
        try await withTaskCancellationHandler {
            do {
                try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                    socket.sendPing { error in
                        if let error { continuation.resume(throwing: error) } else { continuation.resume() }
                    }
                }
                var effect = probe.report(event: .opened)
                while let current = effect {
                    try Task.checkCancellation()
                    switch current {
                    case .send(let text):
                        try await socket.send(.string(text))
                        effect = nil
                    case .close(let result), .complete(let result):
                        if case let .rejected(message) = result { throw TransportError.bridge(code: "PROBE_FAILED", message: message) }
                        return
                    case .open: throw TransportError.invalidResponse
                    }
                    while effect == nil {
                        let frame = try await socket.receive()
                        let text: String
                        switch frame {
                        case .string(let value): text = value
                        case .data(let value): guard let decoded = String(data: value, encoding: .utf8) else { throw TransportError.invalidResponse }; text = decoded
                        @unknown default: throw TransportError.invalidResponse
                        }
                        effect = probe.report(event: .message(text: text))
                    }
                }
                throw TransportError.invalidResponse
            } catch {
                if error is CancellationError || Task.isCancelled { _ = probe.report(event: .aborted); throw CancellationError() }
                if let failure = error as? TransportError { throw failure }
                let status = (socket.response as? HTTPURLResponse)?.statusCode
                let effect = status.map { probe.report(event: .handshakeRejected(status: UInt16(clamping: $0))) } ?? probe.report(event: .socketFailed)
                if case let .close(.rejected(message)) = effect { throw TransportError.bridge(code: "PROBE_FAILED", message: message) }
                throw TransportError.bridge(code: "PROBE_FAILED", message: "Could not reach the bridge.")
            }
        } onCancel: { socket.cancel(with: .goingAway, reason: nil) }
    }
}
