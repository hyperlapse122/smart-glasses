import EvenRealitiesCore

public extension DeviceRole {
    var coreRole: EvenRealitiesCore.DeviceRole {
        switch self {
        case .right: .g2Right
        case .left: .g2Left
        case .ring: .r1
        }
    }

    init(coreRole: EvenRealitiesCore.DeviceRole) {
        switch coreRole {
        case .g2Right: self = .right
        case .g2Left: self = .left
        case .r1: self = .ring
        }
    }
}
