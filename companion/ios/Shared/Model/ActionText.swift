import Foundation

enum ActionText {
    private static let requestBytes = 4 * 1_024
    private static let envelopeBytes = 512

    static func trimmed(_ text: String) -> String {
        text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func fits(_ text: String) -> Bool {
        do {
            return try JSONEncoder().encode(trimmed(text)).count <= requestBytes - envelopeBytes
        } catch {
            return false
        }
    }

    static func isSendable(_ text: String) -> Bool {
        !trimmed(text).isEmpty && fits(text)
    }
}
