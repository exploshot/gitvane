import Foundation
import LocalAuthentication

enum OwnerAnswer {
    case confirmed
    case declined
    case impossible
}

protocol OwnerCheck: Sendable {
    func confirm(_ reason: String) async -> OwnerAnswer
}

struct DeviceOwnerCheck: OwnerCheck {
    func confirm(_ reason: String) async -> OwnerAnswer {
        let context = LAContext()
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) else {
            return .impossible
        }
        do {
            return try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
                ? .confirmed : .declined
        } catch {
            return .declined
        }
    }
}
