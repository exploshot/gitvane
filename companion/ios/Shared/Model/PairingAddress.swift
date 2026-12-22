import Foundation
import Network

enum PairingRejection: Error, Equatable {
    case notAPairingCode
    case otherVersion
    case damaged
}

struct PairingAddress: Equatable {
    let address: ComputerAddress
    let secret: String
    let host: String

    private static let maximumLength = 2_048
    private static let hexLength = 64
    private static let maximumRoutes = 8

    init(_ scanned: String) throws(PairingRejection) {
        guard scanned.utf8.count <= Self.maximumLength,
            let parts = URLComponents(string: scanned.trimmingCharacters(in: .whitespacesAndNewlines)),
            parts.scheme == "gitvane", parts.host == "pair", parts.path.isEmpty
        else { throw .notAPairingCode }
        let formEncodedQuery = parts.percentEncodedQuery
        var query = URLComponents()
        query.percentEncodedQuery = formEncodedQuery?.replacing("+", with: "%20")
        let fields = Dictionary(
            grouping: query.queryItems ?? [], by: \.name
        ).mapValues { $0.compactMap(\.value) }
        guard Self.single("v", fields) == "1" else { throw .otherVersion }
        guard let node = Self.single("node", fields), Self.isHex(node),
            let secret = Self.single("secret", fields), Self.isHex(secret),
            let host = Self.single("name", fields).map({ HostText.line($0) }), !host.isEmpty
        else { throw .damaged }
        let relays = fields["relay", default: []]
        let addresses = fields["addr", default: []]
        guard relays.count <= 1, relays.allSatisfy(Self.isRelay),
            addresses.count <= Self.maximumRoutes, addresses.allSatisfy(Self.isSocketAddress),
            !relays.isEmpty || !addresses.isEmpty
        else { throw .damaged }
        self.secret = secret
        self.host = host
        address = ComputerAddress(node: node, relay: relays.first, addresses: addresses)
    }

    private static func single(_ name: String, _ fields: [String: [String]]) -> String? {
        let values = fields[name, default: []]
        return values.count == 1 ? values.first : nil
    }

    private static func isHex(_ text: String) -> Bool {
        text.utf8.count == hexLength && text.utf8.allSatisfy { (0x30...0x39).contains($0) || (0x61...0x66).contains($0) }
    }

    private static func isRelay(_ text: String) -> Bool {
        guard let url = URLComponents(string: text) else { return false }
        return ["https", "http"].contains(url.scheme) && url.host?.isEmpty == false && url.user == nil
    }

    private static func isSocketAddress(_ text: String) -> Bool {
        guard let colon = text.lastIndex(of: ":"), UInt16(text[text.index(after: colon)...]) != nil
        else { return false }
        let host = text[..<colon].trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        return IPv4Address(host) != nil || IPv6Address(host) != nil
    }
}
