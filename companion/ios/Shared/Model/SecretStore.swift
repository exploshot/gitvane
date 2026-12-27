import Foundation
import Security

protocol SecretStore: Sendable {
    func read(_ item: SecretItem) throws -> Data?
    func write(_ data: Data, to item: SecretItem) throws
}

enum SecretItem: String {
    case phoneKey = "phone-key"
    case computers
    case sequence
}

struct SecretStoreFailure: Error {
    let status: OSStatus
}

extension SecretStore {
    func value<Value: Decodable>(_ type: Value.Type, in item: SecretItem) throws -> Value? {
        try read(item).map { try JSONDecoder().decode(type, from: $0) }
    }

    func store(_ value: some Encodable, in item: SecretItem) throws {
        try write(JSONEncoder().encode(value), to: item)
    }
}

struct Keychain: SecretStore {
    private static let service = "dev.gitvane.companion"

    private func query(_ item: SecretItem) -> [CFString: Any] {
        [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: Self.service,
            kSecAttrAccount: item.rawValue,
            kSecAttrSynchronizable: false,
            kSecUseDataProtectionKeychain: true,
        ]
    }

    func read(_ item: SecretItem) throws -> Data? {
        var found: CFTypeRef?
        let wanted = query(item).merging([kSecReturnData: true]) { $1 }
        let status = SecItemCopyMatching(wanted as CFDictionary, &found)
        switch status {
        case errSecSuccess: return found as? Data
        case errSecItemNotFound: return nil
        default: throw SecretStoreFailure(status: status)
        }
    }

    func write(_ data: Data, to item: SecretItem) throws {
        let value: [CFString: Any] = [
            kSecValueData: data,
            kSecAttrAccessible: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
        ]
        var status = SecItemUpdate(query(item) as CFDictionary, value as CFDictionary)
        if status == errSecItemNotFound {
            status = SecItemAdd(query(item).merging(value) { $1 } as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw SecretStoreFailure(status: status) }
    }
}
