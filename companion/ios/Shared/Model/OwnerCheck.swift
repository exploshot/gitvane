import Foundation
import LocalAuthentication

enum OwnerAnswer {
    case confirmed
    case declined
    case impossible
}

protocol OwnerCheck: Sendable {
    func confirm(_ reason: String) async -> OwnerAnswer
    func confirmByBiometry(_ reason: String) async -> OwnerAnswer
}

struct DeviceOwnerCheck: OwnerCheck {
    static var hasPasscode: Bool {
        LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: nil)
    }

    func confirm(_ reason: String) async -> OwnerAnswer {
        let context = LAContext()
        do {
            return try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
                ? .confirmed : .declined
        } catch LAError.passcodeNotSet {
            return .impossible
        } catch {
            return .declined
        }
    }

    func confirmByBiometry(_ reason: String) async -> OwnerAnswer {
        let context = LAContext()
        context.localizedFallbackTitle = ""
        do {
            return try await context.evaluatePolicy(
                .deviceOwnerAuthenticationWithBiometrics, localizedReason: reason)
                ? .confirmed : .declined
        } catch LAError.passcodeNotSet, LAError.biometryNotAvailable, LAError.biometryNotEnrolled,
            LAError.biometryLockout
        {
            return .impossible
        } catch {
            return .declined
        }
    }
}
