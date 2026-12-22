import Foundation
import Observation
import UIKit

@MainActor @Observable
final class PairingModel: Identifiable {
    enum Stage {
        case scan
        case confirm(PairingAddress)
        case connecting
        case comparing(fingerprint: String)
        case failed(String)
    }

    private(set) var stage = Stage.scan
    private(set) var scanProblem: String?
    var phoneName = UIDevice.current.name

    static let nameLimit = 60

    @ObservationIgnored private var connection: (any CompanionConnection)?
    @ObservationIgnored private let open: OpenConnection
    @ObservationIgnored private let identity: () throws -> PhoneIdentity
    @ObservationIgnored private let paired: (Computer, any CompanionConnection) -> Void

    init(
        open: @escaping OpenConnection, identity: @escaping () throws -> PhoneIdentity,
        paired: @escaping (Computer, any CompanionConnection) -> Void
    ) {
        self.open = open
        self.identity = identity
        self.paired = paired
    }

    func read(_ scanned: String) {
        guard case .scan = stage else { return }
        do {
            stage = .confirm(try PairingAddress(scanned))
            scanProblem = nil
        } catch {
            scanProblem = Refusal.text(of: error)
        }
    }

    func scanAgain() {
        cancel()
        stage = .scan
        scanProblem = nil
    }

    func cancel() {
        connection?.close()
        connection = nil
    }

    func pair(_ code: PairingAddress) async -> Bool {
        stage = .connecting
        do {
            let phone = try identity()
            let connection = try open(phone.key, code.address)
            self.connection = connection
            try await connection.pair(
                secret: code.secret, phoneName: HostText.line(phoneName, limit: Self.nameLimit))
            stage = .comparing(fingerprint: phone.fingerprint)
            let answer = try await connection.pairingAnswer()
            guard self.connection === connection else { return false }
            self.connection = nil
            paired(Computer(address: code.address, paired: answer), connection)
            return true
        } catch {
            guard case .scan = stage else {
                cancel()
                stage = .failed(Refusal.text(of: error))
                return false
            }
            return false
        }
    }
}
