import SwiftUI

enum MarkdownNote: String, CaseIterable, Sendable {
    case note, tip, important, warning, caution
}

struct MarkdownItem: Sendable {
    let ordinal: Int?
    let isDone: Bool?
    let blocks: [MarkdownBlock]
}

enum MarkdownBlock: Sendable {
    case paragraph(AttributedString)
    case heading(Int, AttributedString)
    case code(String)
    case list([MarkdownItem])
    case quote([MarkdownBlock])
    case note(MarkdownNote, [MarkdownBlock])
    case table([PresentationIntent.TableColumn.Alignment], header: [AttributedString], rows: [[AttributedString]])
    case rule
    case details(summary: AttributedString?, isExpanded: Bool, blocks: [MarkdownBlock])
}

enum MarkdownDocument {
    static let characterLimit = 16_000
    static let blockLimit = 600
    static let depthLimit = 24
    static let columnLimit = 20
    private static let linkLimit = 2_048
    private static let previewLimit = 200

    static func blocks(_ source: String) -> [MarkdownBlock] {
        let text = bounded(source)
        guard !isTooDeep(text), !forgesMark(text) else { return plain(text) }
        let (marked, links) = MarkdownSource.markingHTML(text)
        do {
            let parsed = try AttributedString(
                markdown: marked, options: .init(interpretedSyntax: .full))
            var builder = MarkdownTree(links: links.map { link(URL(string: $0)) })
            let blocks = builder.blocks(parsed)
            if builder.isTooLarge { return plain(text) }
            if blocks.isEmpty, !marked.allSatisfy(\.isWhitespace) { return plain(text) }
            return blocks
        } catch {
            return plain(text)
        }
    }

    static func preview(_ source: String) -> String {
        HostText.line(words(blocks(source)), limit: previewLimit)
    }

    private static func words(_ blocks: [MarkdownBlock]) -> String {
        blocks.map { block in
            switch block {
            case .paragraph(let text), .heading(_, let text): String(text.characters)
            case .code(let code): code
            case .list(let items): items.map { words($0.blocks) }.joined(separator: " ")
            case .quote(let blocks), .note(_, let blocks): words(blocks)
            case .table(_, let header, let rows):
                ([header] + rows).joined().map { String($0.characters) }.joined(separator: " ")
            case .rule: ""
            case .details(let summary, _, let blocks): summary.map { String($0.characters) } ?? words(blocks)
            }
        }.joined(separator: " ")
    }

    static func link(_ url: URL?) -> URL? {
        guard let url, let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https",
            url.host()?.isEmpty == false,
            url.user() == nil, url.password() == nil, url.absoluteString.utf8.count <= linkLimit
        else { return nil }
        return url
    }

    static func visible(_ text: some StringProtocol) -> String {
        String(String.UnicodeScalarView(
            text.unicodeScalars.filter { $0 == "\n" || $0 == "\t" || !HostText.isHidden($0) }))
    }

    private static func bounded(_ source: String) -> String {
        var scalars = String.UnicodeScalarView()
        var count = 0
        for scalar in source.unicodeScalars where scalar == "\n" || scalar == "\t" || !HostText.isHidden(scalar) {
            if count == characterLimit {
                scalars.append("…")
                break
            }
            scalars.append(scalar)
            count += 1
        }
        return String(scalars).trimmingCharacters(in: .newlines)
    }

    private static func isTooDeep(_ text: String) -> Bool {
        text.split(separator: "\n").contains { line in
            line.prefix { " \t>-*+.)0123456789".contains($0) }.count { ">-*+.)".contains($0) } > depthLimit
                && !line.allSatisfy { " \t-*_".contains($0) }
        }
    }

    private static func forgesMark(_ text: String) -> Bool {
        text.matches(of: /&#(?:[xX]([0-9a-fA-F]{1,6})|([0-9]{1,7}));/).contains { match in
            let value = match.output.1.flatMap { UInt32($0, radix: 16) } ?? match.output.2.flatMap { UInt32($0) }
            return value.map { MarkdownMark.reserved.contains($0) } == true
        }
    }

    private static func plain(_ text: String) -> [MarkdownBlock] {
        text.isEmpty ? [] : [.paragraph(AttributedString(text))]
    }
}

private struct MarkdownTree {
    private final class Node {
        let kind: PresentationIntent.Kind
        let identity: Int
        var children: [Node] = []
        var runs: [(text: String, inline: InlinePresentationIntent, link: URL?)] = []

        init(_ kind: PresentationIntent.Kind, _ identity: Int) {
            self.kind = kind
            self.identity = identity
        }
    }

    private enum Piece {
        case block(MarkdownBlock)
        case open(isExpanded: Bool)
        case close
        case summary(AttributedString)
    }

    private struct Fold {
        var summary: AttributedString?
        var isExpanded = false
        var blocks: [MarkdownBlock] = []

        var block: MarkdownBlock { .details(summary: summary, isExpanded: isExpanded, blocks: blocks) }
    }

    let links: [URL?]
    private(set) var isTooLarge = false
    private var count = 0

    init(links: [URL?]) {
        self.links = links
    }

    mutating func blocks(_ parsed: AttributedString) -> [MarkdownBlock] {
        let root = Node(.paragraph, 0)
        for run in parsed.runs {
            var node = root
            let path = run.presentationIntent?.components.reversed() ?? []
            if path.count > MarkdownDocument.depthLimit {
                isTooLarge = true
                return []
            }
            for component in path {
                if let last = node.children.last, last.identity == component.identity {
                    node = last
                } else {
                    count += 1
                    if count > MarkdownDocument.blockLimit {
                        isTooLarge = true
                        return []
                    }
                    let child = Node(component.kind, component.identity)
                    node.children.append(child)
                    node = child
                }
            }
            let inline = run.inlinePresentationIntent ?? []
            let isBreak = inline.contains(.softBreak) || inline.contains(.lineBreak)
            let text = isBreak ? "\n" : String(parsed[run.range].characters)
            node.runs.append((text, inline, run.link ?? run.imageURL))
        }
        return folded(root.children, isTop: true, depth: 0)
    }

    private mutating func folded(_ nodes: [Node], isTop: Bool, depth: Int) -> [MarkdownBlock] {
        var folds = [Fold()]
        for node in nodes {
            for piece in pieces(node, isTop: isTop, depth: depth + folds.count - 1) {
                switch piece {
                case .block(let block): folds[folds.count - 1].blocks.append(block)
                case .open(let isExpanded):
                    if depth + folds.count < MarkdownDocument.depthLimit {
                        folds.append(Fold(isExpanded: isExpanded))
                    } else {
                        isTooLarge = true
                    }
                case .close:
                    if folds.count > 1 {
                        let done = folds.removeLast()
                        folds[folds.count - 1].blocks.append(done.block)
                    }
                case .summary(let text):
                    if folds.count > 1, folds[folds.count - 1].summary == nil {
                        folds[folds.count - 1].summary = text
                    } else {
                        folds[folds.count - 1].blocks.append(.paragraph(text))
                    }
                }
            }
        }
        while folds.count > 1 {
            let done = folds.removeLast()
            folds[folds.count - 1].blocks.append(done.block)
        }
        return folds[0].blocks
    }

    private mutating func pieces(_ node: Node, isTop: Bool, depth: Int) -> [Piece] {
        if depth >= MarkdownDocument.depthLimit { isTooLarge = true }
        if isTooLarge { return [] }
        switch node.kind {
        case .paragraph:
            return paragraph(node)
        case .header(let level):
            return [.block(.heading(level, styled(node)))]
        case .codeBlock:
            var code = MarkdownDocument.visible(node.runs.map(\.text).joined())
            if code.hasSuffix("\n") { code.removeLast() }
            return [.block(.code(code))]
        case .thematicBreak:
            return [.block(.rule)]
        case .orderedList, .unorderedList:
            let isOrdered = node.kind == .orderedList
            var items: [MarkdownItem] = []
            for child in node.children {
                guard case .listItem(let ordinal) = child.kind else { continue }
                items.append(item(child, ordinal: isOrdered ? ordinal : nil, depth: depth + 2))
            }
            return [.block(.list(items))]
        case .blockQuote:
            return [.block(quote(folded(node.children, isTop: false, depth: depth + 1), isTop: isTop))]
        case .table(let columns):
            return [.block(table(node, columns.map(\.alignment)))]
        default:
            return node.children.isEmpty
                ? paragraph(node) : folded(node.children, isTop: false, depth: depth + 1).map(Piece.block)
        }
    }

    private func paragraph(_ node: Node) -> [Piece] {
        var text = styled(node)
        let characters = String(text.characters)
        let marks: Set<Character> = [MarkdownMark.foldOpen, MarkdownMark.foldExpanded, MarkdownMark.foldClose]
        if characters.contains(where: marks.contains) {
            return characters.compactMap {
                switch $0 {
                case MarkdownMark.foldOpen: .open(isExpanded: false)
                case MarkdownMark.foldExpanded: .open(isExpanded: true)
                case MarkdownMark.foldClose: .close
                default: nil
                }
            }
        }
        if let first = characters.first, let level = MarkdownMark.headingLevel(first) {
            text.characters.removeFirst()
            let title = trimmed(text)
            return title.characters.isEmpty ? [] : [.block(.heading(level, title))]
        }
        if characters.first == MarkdownMark.summary {
            text.characters.removeFirst()
            return [.summary(trimmed(text))]
        }
        let shown = trimmed(text)
        return shown.characters.isEmpty ? [] : [.block(.paragraph(shown))]
    }

    private func trimmed(_ text: AttributedString) -> AttributedString {
        var text = text
        while text.characters.first?.isWhitespace == true { text.characters.removeFirst() }
        while text.characters.last?.isWhitespace == true { text.characters.removeLast() }
        return text
    }

    private func styled(_ node: Node) -> AttributedString {
        var result = AttributedString()
        var bold = 0, italic = 0, code = 0, low = 0, high = 0, strike = 0
        var anchor: URL?
        for run in node.runs {
            var piece = ""
            func flush() {
                guard !piece.isEmpty else { return }
                var part = AttributedString(MarkdownDocument.visible(piece.map(String.init).joined()))
                var inline = run.inline.subtracting([.softBreak, .lineBreak, .inlineHTML, .blockHTML])
                if bold > 0 { inline.insert(.stronglyEmphasized) }
                if italic > 0 { inline.insert(.emphasized) }
                if code > 0 { inline.insert(.code) }
                if strike > 0 { inline.insert(.strikethrough) }
                if !inline.isEmpty { part.inlinePresentationIntent = inline }
                if inline.contains(.code) { part.backgroundColor = Palette.border }
                if low > 0 || high > 0 {
                    part.font = .caption2
                    part.baselineOffset = high > 0 ? 5 : -2
                }
                if let link = anchor ?? MarkdownDocument.link(run.link) {
                    part.link = link
                    part.underlineStyle = .single
                }
                result += part
                piece = ""
            }
            for character in run.text {
                switch character {
                case MarkdownMark.boldOpen: flush(); bold += 1
                case MarkdownMark.boldClose: flush(); bold = max(0, bold - 1)
                case MarkdownMark.italicOpen: flush(); italic += 1
                case MarkdownMark.italicClose: flush(); italic = max(0, italic - 1)
                case MarkdownMark.codeOpen: flush(); code += 1
                case MarkdownMark.codeClose: flush(); code = max(0, code - 1)
                case MarkdownMark.lowOpen: flush(); low += 1
                case MarkdownMark.lowClose: flush(); low = max(0, low - 1)
                case MarkdownMark.highOpen: flush(); high += 1
                case MarkdownMark.highClose: flush(); high = max(0, high - 1)
                case MarkdownMark.strikeOpen: flush(); strike += 1
                case MarkdownMark.strikeClose: flush(); strike = max(0, strike - 1)
                case MarkdownMark.linkClose: flush(); anchor = nil
                case MarkdownMark.lineBreak: piece.append("\n")
                case MarkdownMark.foldOpen, MarkdownMark.foldExpanded, MarkdownMark.foldClose,
                    MarkdownMark.summary:
                    flush()
                    result += AttributedString(String(character))
                default:
                    if let index = MarkdownMark.linkIndex(character), links.indices.contains(index) {
                        flush()
                        anchor = links[index]
                    } else if MarkdownMark.headingLevel(character) != nil {
                        flush()
                        result += AttributedString(String(character))
                    } else {
                        piece.append(character)
                    }
                }
            }
            flush()
        }
        return result
    }

    private mutating func item(_ node: Node, ordinal: Int?, depth: Int) -> MarkdownItem {
        var blocks = folded(node.children, isTop: false, depth: depth)
        var isDone: Bool?
        if case .paragraph(var text) = blocks.first,
            let task = String(text.characters.prefix(4)).wholeMatch(of: /\[([ xX])\]\s/) {
            isDone = task.output.1 != " "
            text.characters.removeFirst(4)
            blocks[0] = .paragraph(text)
        }
        return MarkdownItem(ordinal: ordinal, isDone: isDone, blocks: blocks)
    }

    private func quote(_ blocks: [MarkdownBlock], isTop: Bool) -> MarkdownBlock {
        guard isTop, case .paragraph(var text) = blocks.first else { return .quote(blocks) }
        let line = String(text.characters.prefix { $0 != "\n" }).trimmingCharacters(in: .whitespaces)
        guard let note = MarkdownNote.allCases.first(where: { line.uppercased() == "[!\($0.rawValue.uppercased())]" })
        else { return .quote(blocks) }
        var rest = Array(blocks.dropFirst())
        if let end = text.characters.firstIndex(of: "\n") {
            text.removeSubrange(text.startIndex..<text.characters.index(after: end))
            rest.insert(.paragraph(text), at: 0)
        }
        return rest.isEmpty ? .quote(blocks) : .note(note, rest)
    }

    private mutating func table(
        _ node: Node, _ alignments: [PresentationIntent.TableColumn.Alignment]
    ) -> MarkdownBlock {
        let columns = alignments.count
        if columns > MarkdownDocument.columnLimit {
            isTooLarge = true
            return .rule
        }
        var header = Array(repeating: AttributedString(), count: columns)
        var rows: [[AttributedString]] = []
        for row in node.children {
            var cells = Array(repeating: AttributedString(), count: columns)
            for cell in row.children {
                guard case .tableCell(let column) = cell.kind, cells.indices.contains(column) else { continue }
                cells[column] = styled(cell)
            }
            if row.kind == .tableHeaderRow { header = cells } else { rows.append(cells) }
        }
        return .table(alignments, header: header, rows: rows)
    }
}
