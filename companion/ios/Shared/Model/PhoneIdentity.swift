import CryptoKit
import Foundation

struct PhoneIdentity {
    let key: Data
    let fingerprint: String

    private static let fingerprintBytes = 16
    private static let groupLength = 4

    init(_ secrets: any SecretStore) throws {
        let held: Curve25519.Signing.PrivateKey
        if let stored = try secrets.read(.phoneKey) {
            held = try Curve25519.Signing.PrivateKey(rawRepresentation: stored)
        } else {
            held = Curve25519.Signing.PrivateKey()
            try secrets.write(held.rawRepresentation, to: .phoneKey)
        }
        key = held.rawRepresentation
        fingerprint = Self.fingerprint(of: held.publicKey.rawRepresentation)
    }

    static func fingerprint(ofNode node: String) -> String {
        let digits = Array(node)
        return fingerprint(of: Data(stride(from: 0, to: digits.count - 1, by: 2).compactMap {
            UInt8(String(digits[$0...($0 + 1)]), radix: 16)
        }))
    }

    private static func fingerprint(of publicKey: Data) -> String {
        SHA256.hash(data: publicKey).prefix(fingerprintBytes)
            .map { String(format: "%02x", $0) }.joined()
    }

    static func grouped(_ fingerprint: String) -> String {
        let digits = Array(fingerprint)
        return stride(from: 0, to: digits.count, by: groupLength)
            .map { String(digits[$0..<min($0 + groupLength, digits.count)]) }
            .joined(separator: " ")
    }
}
