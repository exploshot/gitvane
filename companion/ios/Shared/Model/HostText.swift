import Foundation

enum HostText {
    static let lineLimit = 1_024
    static let passageLimit = 4_000
    private static let commitLength = 10
    private static let blankLetters: Set<Unicode.Scalar> = ["\u{115f}", "\u{1160}", "\u{2800}", "\u{3164}", "\u{ffa0}"]

    static func line(_ text: String, limit: Int = lineLimit) -> String {
        bounded(text.split(whereSeparator: \.isWhitespace).joined(separator: " "), limit: limit) { _ in false }
    }

    static func commit(_ hash: String) -> String {
        String(line(hash).prefix(commitLength))
    }

    static func passage(_ text: String) -> String {
        bounded(text.trimmingCharacters(in: .whitespacesAndNewlines), limit: passageLimit) {
            $0 == "\n" || $0 == "\t"
        }
    }

    static func arguments(_ text: String) -> (shown: String, cut: Int) {
        var shown = String.UnicodeScalarView()
        for scalar in text.unicodeScalars.prefix(passageLimit) {
            if scalar == "\n" || !(isHidden(scalar) || scalar.properties.isDefaultIgnorableCodePoint) {
                shown.append(scalar)
            } else {
                shown.append(contentsOf: String(format: "\\u%04X", scalar.value).unicodeScalars)
            }
        }
        return (String(shown), max(0, text.unicodeScalars.count - passageLimit))
    }

    static func revealed(_ text: String) -> String {
        let scalars = Array(text.unicodeScalars)
        var shown = String.UnicodeScalarView()
        var followsEmoji = false
        for (index, scalar) in scalars.enumerated() {
            let joins = joinsEmoji(
                scalar, previous: index > 0 ? scalars[index - 1] : nil, followsEmoji: followsEmoji,
                next: index + 1 < scalars.count ? scalars[index + 1] : nil)
            if !joins, isHidden(scalar) || scalar.properties.isDefaultIgnorableCodePoint {
                shown.append(contentsOf: "\\u{\(String(scalar.value, radix: 16))}".unicodeScalars)
            } else {
                shown.append(scalar)
            }
            followsEmoji = isEmojiBase(scalar) || joins
        }
        return String(shown)
    }

    private static func isEmojiBase(_ scalar: Unicode.Scalar) -> Bool {
        scalar.properties.isEmoji && !scalar.isASCII
    }

    private static func joinsEmoji(
        _ scalar: Unicode.Scalar, previous: Unicode.Scalar?, followsEmoji: Bool, next: Unicode.Scalar?
    ) -> Bool {
        switch scalar {
        case "\u{fe0e}", "\u{fe0f}":
            guard let previous else { return false }
            return isEmojiBase(previous) || (previous.properties.isEmoji && next == "\u{20e3}")
        case "\u{200d}":
            return followsEmoji && next.map(isEmojiBase) == true
        default:
            return false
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
            blankLetters.contains(scalar)
        }
    }
}
