import Foundation

enum HostText {
    static let lineLimit = 1_024
    static let passageLimit = 4_000
    private static let commitLength = 10

    static func line(_ text: String, limit: Int = lineLimit) -> String {
        bounded(text.trimmingCharacters(in: .whitespacesAndNewlines), limit: limit) { _ in false }
    }

    static func commit(_ hash: String) -> String {
        String(line(hash).prefix(commitLength))
    }

    static func passage(_ text: String) -> String {
        bounded(text.trimmingCharacters(in: .whitespacesAndNewlines), limit: passageLimit) {
            $0 == "\n" || $0 == "\t"
        }
    }

    static func output(_ text: Substring) -> String {
        bounded(withoutTerminalCodes(text), limit: lineLimit) { $0 == "\t" }
    }

    private static func withoutTerminalCodes(_ text: Substring) -> String {
        guard text.contains("\u{1b}") else { return String(text) }
        return String(text.replacing(/\x{1b}(\[[0-?]*[ -\/]*[@-~]|\][^\x{07}\x{1b}]*(\x{07}|\x{1b}\\)?|.)/, with: ""))
    }

    private static func bounded(
        _ text: String, limit: Int, keeping kept: (Unicode.Scalar) -> Bool
    ) -> String {
        var shown = String.UnicodeScalarView()
        var count = 0
        for scalar in text.unicodeScalars where kept(scalar) || !isHidden(scalar) {
            if count == limit {
                shown.append("…")
                break
            }
            shown.append(scalar)
            count += 1
        }
        return String(shown)
    }

    private static func isHidden(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.properties.generalCategory {
        case .control, .lineSeparator, .paragraphSeparator, .privateUse, .surrogate, .unassigned:
            true
        case .format:
            scalar != "\u{200d}"
        default:
            false
        }
    }
}
