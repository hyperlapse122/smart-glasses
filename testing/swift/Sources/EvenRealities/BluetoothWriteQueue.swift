import Foundation

public enum BluetoothOperationError: LocalizedError {
    case writeBackpressure
    case readTimeout
    case writeTimeout
    case subscriptionTimeout
    case disconnectTimeout
    case unsupportedCharacteristicOperation(String)

    public var errorDescription: String? {
        switch self {
        case .writeBackpressure: "The Bluetooth write queue is full."
        case .readTimeout: "The Bluetooth read timed out."
        case .writeTimeout: "The Bluetooth write timed out."
        case .subscriptionTimeout: "The Bluetooth subscription timed out."
        case .disconnectTimeout: "Bluetooth did not confirm disconnection."
        case .unsupportedCharacteristicOperation(let uuid): "Characteristic \(uuid) does not support this Bluetooth operation."
        }
    }
}

@MainActor
final class BluetoothWriteQueue {
    private struct Request {
        let id: UUID
        let continuation: CheckedContinuation<Void, Error>
        let send: @MainActor (UUID) async throws -> Void
        let invalidate: @MainActor (Error) -> Void
    }

    private let limit: Int
    private let timeout: Duration
    private var waiting: [Request] = []
    private var active: Request?
    private var worker: Task<Void, Never>?
    private var deadline: Task<Void, Never>?
    private var closed = false

    init(limit: Int = 32, timeout: Duration = .milliseconds(800)) {
        self.limit = limit
        self.timeout = timeout
    }

    func write(send: @escaping @MainActor (UUID) async throws -> Void,
               invalidate: @escaping @MainActor (Error) -> Void) async throws {
        try Task.checkCancellation()
        guard !closed else { throw TransportError.connectionClosed }
        guard active == nil || waiting.count < limit else { throw BluetoothOperationError.writeBackpressure }
        let id = UUID()
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                waiting.append(Request(id: id, continuation: continuation, send: send, invalidate: invalidate))
                startNext()
            }
        } onCancel: {
            Task { @MainActor in self.cancel(id) }
        }
    }

    private func startNext() {
        guard active == nil, !waiting.isEmpty else { return }
        let request = waiting.removeFirst()
        active = request
        deadline = Task {
            do { try await Task.sleep(for: timeout) } catch { return }
            abandon(request.id, error: BluetoothOperationError.writeTimeout)
        }
        worker = Task {
            let result: Result<Void, Error>
            do {
                try Task.checkCancellation()
                try await request.send(request.id)
                result = .success(())
            } catch {
                result = .failure(error)
            }
            guard active?.id == request.id else { return }
            deadline?.cancel()
            deadline = nil
            worker = nil
            active = nil
            request.continuation.resume(with: result)
            startNext()
        }
    }

    private func cancel(_ id: UUID) {
        if let index = waiting.firstIndex(where: { $0.id == id }) {
            waiting.remove(at: index).continuation.resume(throwing: CancellationError())
        } else {
            abandon(id, error: CancellationError())
        }
    }

    private func abandon(_ id: UUID, error: Error) {
        guard let request = active, request.id == id else { return }
        close(error)
        request.invalidate(error)
    }

    func close(_ error: Error) {
        closed = true
        deadline?.cancel()
        deadline = nil
        worker?.cancel()
        worker = nil
        let request = active
        active = nil
        let requests = waiting
        waiting.removeAll()
        request?.continuation.resume(throwing: error)
        requests.forEach { $0.continuation.resume(throwing: error) }
    }
}
