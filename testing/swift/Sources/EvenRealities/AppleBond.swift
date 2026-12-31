/// Reports explicit OS bond control on Apple platforms supported by this SDK.
public enum AppleBond {
    public enum State: String, Sendable {
        case unsupported
    }

    public enum Reason: String, Sendable {
        case unsupportedPlatform = "unsupported_platform"
    }

    public struct Status: Equatable, Sendable {
        public let supported: Bool
        public let available: Bool
        public let state: State
        public let reason: Reason
    }

    public struct EnsureResult: Equatable, Sendable {
        public let status: Status
        public let completed: Bool
    }

    public struct UnbondResult: Equatable, Sendable {
        public let status: Status
        public let removed: Bool
    }

    public static let isSupported = false

    /// Returns the same unsupported status for a peripheral UUID or Bluetooth address.
    public static func bondState(_ address: String) -> Status { unsupported }

    public static func ensureBond(_ address: String) -> EnsureResult {
        EnsureResult(status: unsupported, completed: false)
    }

    public static func unbond(_ address: String) -> UnbondResult {
        UnbondResult(status: unsupported, removed: false)
    }

    private static let unsupported = Status(
        supported: isSupported, available: false, state: .unsupported, reason: .unsupportedPlatform
    )
}
