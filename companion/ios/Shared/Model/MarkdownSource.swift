import Foundation

enum MarkdownMark {
    static let boldOpen: Character = "\u{e000}"
    static let boldClose: Character = "\u{e001}"
    static let italicOpen: Character = "\u{e002}"
    static let italicClose: Character = "\u{e003}"
    static let codeOpen: Character = "\u{e004}"
    static let codeClose: Character = "\u{e005}"
    static let lowOpen: Character = "\u{e006}"
    static let lowClose: Character = "\u{e007}"
    static let highOpen: Character = "\u{e008}"
    static let highClose: Character = "\u{e009}"
    static let lineBreak: Character = "\u{e00a}"
    static let foldOpen: Character = "\u{e010}"
    static let foldExpanded: Character = "\u{e011}"
    static let foldClose: Character = "\u{e012}"
    static let summary: Character = "\u{e013}"
    static let linkClose: Character = "\u{e014}"
    static let strikeOpen: Character = "\u{e015}"
    static let strikeClose: Character = "\u{e016}"

    private static let headingBase: UInt32 = 0xe020
    private static let linkBase: UInt32 = 0xe100
    private static let linkEnd: UInt32 = 0xf900

    static let reserved: Range<UInt32> = 0xe000..<linkEnd

    static func heading(_ level: Int) -> Character? {
        Unicode.Scalar(headingBase + UInt32(level)).map(Character.init)
    }

    static func headingLevel(_ mark: Character) -> Int? {
        offset(mark, from: headingBase + 1, to: headingBase + 7).map { $0 + 1 }
    }

    static func link(_ index: Int) -> Character? {
        let value = linkBase + UInt32(index)
        return value < linkEnd ? Unicode.Scalar(value).map(Character.init) : nil
    }

    static func linkIndex(_ mark: Character) -> Int? {
        offset(mark, from: linkBase, to: linkEnd)
    }

    private static func offset(_ mark: Character, from: UInt32, to: UInt32) -> Int? {
        guard let value = mark.unicodeScalars.first?.value, value >= from, value < to else { return nil }
        return Int(value - from)
    }
}

struct MarkdownSource {
    private static let tagLimit = 2_000
    private static let inlineTags: [String: (Character, Character)] = [
        "b": (MarkdownMark.boldOpen, MarkdownMark.boldClose),
        "strong": (MarkdownMark.boldOpen, MarkdownMark.boldClose),
        "i": (MarkdownMark.italicOpen, MarkdownMark.italicClose),
        "em": (MarkdownMark.italicOpen, MarkdownMark.italicClose),
        "code": (MarkdownMark.codeOpen, MarkdownMark.codeClose),
        "sub": (MarkdownMark.lowOpen, MarkdownMark.lowClose),
        "sup": (MarkdownMark.highOpen, MarkdownMark.highClose),
        "del": (MarkdownMark.strikeOpen, MarkdownMark.strikeClose),
        "s": (MarkdownMark.strikeOpen, MarkdownMark.strikeClose),
        "strike": (MarkdownMark.strikeOpen, MarkdownMark.strikeClose),
    ]
    private static let blockTags: Set<String> = [
        "address", "article", "aside", "blockquote", "center", "dd", "div", "dl", "dt", "figure",
        "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "li", "ol", "p", "pre",
        "section", "table", "tbody", "tfoot", "thead", "tr", "ul",
    ]
    private static let cellTags: Set<String> = ["td", "th"]

    private let tag =
        /<(\/?)([A-Za-z][A-Za-z0-9-]*)((?:\s+[^\s"'=<>`\/]+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s"'=<>`]+))?)*)\s*\/?>/
    private let marker = /[ \t>]*(?:[-*+]|[0-9]{1,9}[.)])[ \t]+/
    private var rest: Substring
    private var out = ""
    private var isAtLineStart = true
    private var continuation = ""
    private var fence: (mark: Character, length: Int, depth: Int)?
    private var followsBlank = true
    private var isInIndentedCode = false
    private var isInList = false
    private var isInTableRow = false
    private var isInSummary = false
    private var unclosedCode: Set<Int> = []
    private var hasNoCommentEnd = false
    private var links: [String] = []

    private init(_ text: String) {
        rest = text[...]
    }

    static func markingHTML(_ text: String) -> (text: String, links: [String]) {
        var source = MarkdownSource(text)
        source.scan()
        return (source.out, source.links)
    }

    private mutating func scan() {
        while let next = rest.first {
            if isAtLineStart, takeVerbatimLine() { continue }
            switch next {
            case "\n":
                copy(1)
                isAtLineStart = true
            case "\\":
                copy(rest.dropFirst().first == "\n" ? 1 : 2)
            case "`":
                takeCodeSpan()
            case "<":
                takeAngle()
            case "!" where rest.hasPrefix("![]"):
                out += "![\(String(localized: .markdownPicture))]"
                rest.removeFirst(3)
            default:
                copy(1)
                let plain = rest.prefix { !"\n\\`<!".contains($0) }
                copy(plain.count)
            }
        }
    }

    private mutating func copy(_ count: Int) {
        out += rest.prefix(count)
        rest = rest.dropFirst(count)
    }

    private mutating func takeVerbatimLine() -> Bool {
        isAtLineStart = false
        let line = rest.prefix { $0 != "\n" }
        let quote = line.prefixMatch(of: /(?:[ \t]{0,3}>[ \t]?)*/)?.output ?? ""
        let depth = quote.count { $0 == ">" }
        var body = line.dropFirst(quote.count)
        let marker = body.prefixMatch(of: /[ \t]*(?:[-*+]|[0-9]{1,9}[.)])[ \t]+/)?.output ?? ""
        let indented = body.hasPrefix("    ") || body.hasPrefix("\t")
        body = body.dropFirst(marker.count).drop { $0 == " " || $0 == "\t" }

        if let open = fence, depth >= open.depth {
            let run = body.prefix { $0 == open.mark }
            if run.count >= open.length, body.dropFirst(run.count).allSatisfy(\.isWhitespace) { fence = nil }
            return takeLine(line.count)
        }
        fence = nil
        if body.isEmpty, marker.isEmpty {
            followsBlank = true
            unclosedCode = []
            return takeLine(line.count)
        }
        defer { followsBlank = false }
        if indented, !isInList, followsBlank || isInIndentedCode {
            isInIndentedCode = true
            return takeLine(line.count)
        }
        isInIndentedCode = false
        if !marker.isEmpty { isInList = true } else if followsBlank, !line.hasPrefix(" ") { isInList = false }
        if let mark = body.first, mark == "`" || mark == "~" {
            let run = body.prefix { $0 == mark }
            if run.count >= 3, mark == "~" || !body.dropFirst(run.count).contains("`") {
                fence = (mark, run.count, depth)
                return takeLine(line.count)
            }
        }
        continuation = String(quote) + String(repeating: " ", count: marker.count)
        isInTableRow = body.hasPrefix("|")
        return false
    }

    private mutating func takeLine(_ count: Int) -> Bool {
        copy(count + 1)
        isAtLineStart = true
        return true
    }

    private mutating func takeCodeSpan() {
        let length = rest.prefix { $0 == "`" }.count
        if !unclosedCode.contains(length) {
            var search = rest.dropFirst(length)
            while let found = search.firstIndex(where: { $0 == "`" || $0 == "\n" }) {
                search = search[found...]
                if search.first == "\n" {
                    search = search.dropFirst()
                    if search.prefix(while: { $0 != "\n" }).allSatisfy({ " \t>".contains($0) }) { break }
                } else {
                    let run = search.prefix { $0 == "`" }.count
                    search = search.dropFirst(run)
                    if run == length {
                        copy(rest.distance(from: rest.startIndex, to: search.startIndex))
                        return
                    }
                }
            }
            unclosedCode.insert(length)
        }
        copy(length)
    }

    private mutating func takeAngle() {
        if rest.hasPrefix("<!--") {
            if !hasNoCommentEnd, let end = rest.dropFirst(2).firstRange(of: "-->") {
                rest = rest[end.upperBound...]
            } else {
                hasNoCommentEnd = true
                copy(1)
            }
            return
        }
        let second = rest.dropFirst().first
        let reach = rest.utf8.index(rest.startIndex, offsetBy: Self.tagLimit, limitedBy: rest.endIndex)
        guard second == "/" || second?.isLetter == true,
            let match = rest[..<(reach ?? rest.endIndex)].prefixMatch(of: tag)
        else {
            copy(1)
            return
        }
        rest = rest[match.range.upperBound...]
        apply(match.output.2.lowercased(), closes: !match.output.1.isEmpty, attributes: match.output.3)
    }

    private mutating func apply(_ name: String, closes: Bool, attributes: Substring) {
        if let marks = Self.inlineTags[name] {
            out.append(closes ? marks.1 : marks.0)
        } else if name == "a" {
            appendLink(closes: closes, attributes: attributes)
        } else if name == "br" {
            out.append(MarkdownMark.lineBreak)
        } else if name == "img" {
            appendPicture(attributes)
        } else if Self.cellTags.contains(name) || (isInTableRow || isInSummary) && Self.blockTags.contains(name) {
            out += " "
        } else if name == "details" {
            breakParagraph()
            let isExpanded = attributes.split(whereSeparator: \.isWhitespace).contains {
                $0.lowercased() == "open" || $0.lowercased().hasPrefix("open=")
            }
            out.append(closes ? MarkdownMark.foldClose : isExpanded ? MarkdownMark.foldExpanded : MarkdownMark.foldOpen)
            breakParagraph()
            skipSpaces()
        } else if name == "summary" {
            isInSummary = !closes
            breakParagraph()
            if !closes { out.append(MarkdownMark.summary) }
            skipSpaces()
        } else if Self.blockTags.contains(name) {
            breakParagraph()
            if !closes, name.first == "h", let level = Int(name.dropFirst()),
                let mark = MarkdownMark.heading(level) {
                out.append(mark)
            }
            skipSpaces()
        }
    }

    private mutating func skipSpaces() {
        rest = rest.drop { $0 == " " || $0 == "\t" }
    }

    private mutating func breakParagraph() {
        let isBlank = { (line: Substring) in line.allSatisfy { " \t>".contains($0) } }
        let end = out.lastIndex(of: "\n")
        let current = out[(end.map { out.index(after: $0) } ?? out.startIndex)...]
        if isBlank(current) {
            guard let end else { return }
            let before = out[..<end]
            let previous = before[(before.lastIndex(of: "\n").map { out.index(after: $0) } ?? out.startIndex)...]
            if !isBlank(previous) { out += "\n" + continuation }
        } else if current.wholeMatch(of: marker) == nil {
            out += "\n" + continuation + "\n" + continuation
        }
    }

    private mutating func appendLink(closes: Bool, attributes: Substring) {
        if closes {
            out.append(MarkdownMark.linkClose)
        } else if let address = Self.value("href", in: attributes), let mark = MarkdownMark.link(links.count) {
            links.append(address.replacing("&amp;", with: "&"))
            out.append(mark)
        }
    }

    private mutating func appendPicture(_ attributes: Substring) {
        guard let address = Self.value("src", in: attributes) else { return }
        let description = Self.value("alt", in: attributes) ?? ""
        let shown = description.filter { !"[]\\\n<>`".contains($0) }
        let name = shown.isEmpty ? String(localized: .markdownPicture) : shown
        out += "![\(name)](<\(address.filter { !"<>\n\\".contains($0) })>)"
    }

    private static func value(_ name: String, in attributes: Substring) -> String? {
        let attribute = /\s([^\s"'=<>`\/]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+))/
        for match in attributes.matches(of: attribute) where match.output.1.lowercased() == name {
            return (match.output.2 ?? match.output.3 ?? match.output.4).map(String.init)
        }
        return nil
    }
}
