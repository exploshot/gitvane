import Foundation
import Testing

@testable import CompanionPreviewHost

struct MarkdownTests {
    private func only(_ source: String) throws -> MarkdownBlock {
        let blocks = MarkdownDocument.blocks(source)
        #expect(blocks.count == 1)
        return try #require(blocks.first)
    }

    private func text(_ blocks: [MarkdownBlock]) -> String {
        blocks.map { block in
            switch block {
            case .paragraph(let text), .heading(_, let text): String(text.characters)
            case .code(let code): code
            case .list(let items): items.map { text($0.blocks) }.joined(separator: " ")
            case .quote(let blocks), .note(_, let blocks): text(blocks)
            case .table(_, let header, let rows):
                ([header] + rows).joined().map { String($0.characters) }.joined(separator: " ")
            case .rule: "---"
            case .details(let summary, _, let blocks):
                (summary.map { String($0.characters) } ?? "") + " " + text(blocks)
            }
        }.joined(separator: "\n")
    }

    private func links(_ source: String) -> [String] {
        MarkdownDocument.blocks(source).flatMap { block -> [String] in
            guard case .paragraph(let text) = block else { return [] }
            return text.runs.compactMap { $0.link?.absoluteString }
        }
    }

    private func intents(_ block: MarkdownBlock) -> [String: InlinePresentationIntent] {
        guard case .paragraph(let text) = block else { return [:] }
        return Dictionary(
            text.runs.map { (String(text[$0.range].characters), $0.inlinePresentationIntent ?? []) },
            uniquingKeysWith: { first, _ in first })
    }

    @Test func heading() throws {
        guard case .heading(let level, let title) = try only("## Title") else { return try fail() }
        #expect(level == 2 && String(title.characters) == "Title")
    }

    @Test func emphasisStrikeAndCode() throws {
        let found = intents(try only("**a** _b_ ~~c~~ `d`"))
        #expect(found["a"] == .stronglyEmphasized)
        #expect(found["b"] == .emphasized)
        #expect(found["c"] == .strikethrough)
        #expect(found["d"] == .code)
    }

    @Test func htmlStyles() throws {
        let block = try only("<b>a</b> <strong>b</strong> <i>c</i> <em>d</em> <code>e</code><br>f<sub>g</sub><sup>h</sup>")
        let found = intents(block)
        #expect(found["a"] == .stronglyEmphasized && found["b"] == .stronglyEmphasized)
        #expect(found["c"] == .emphasized && found["d"] == .emphasized && found["e"] == .code)
        #expect(text([block]) == "a b c d e\nfgh")
    }

    @Test func htmlAnchors() {
        #expect(links("<a href=\"https://example.org/a?x=1&amp;y=2\">go</a>") == ["https://example.org/a?x=1&y=2"])
        let linked = "<a href='https://example.org/run'><img src='https://example.org/b.svg' alt='Report'></a> after"
        #expect(links(linked) == ["https://example.org/run"])
        #expect(text(MarkdownDocument.blocks(linked)) == "Report after")
        for refused in ["javascript:alert(1)", "file:///etc/hosts", "/relative"] {
            #expect(links("<a href=\"\(refused)\">x</a>").isEmpty)
            #expect(text(MarkdownDocument.blocks("<a href=\"\(refused)\">x</a>")) == "x")
        }
    }

    @Test func htmlStrike() throws {
        let found = intents(try only("<del>a</del> <s>b</s> <strike>c</strike>"))
        #expect(found["a"] == .strikethrough && found["b"] == .strikethrough && found["c"] == .strikethrough)
    }

    @Test(arguments: 1...6)
    func htmlHeading(depth: Int) throws {
        guard case .heading(let level, let title) = try only("<h\(depth)>\nTitle\n</h\(depth)>") else {
            return try fail()
        }
        #expect(level == depth && String(title.characters) == "Title")
    }

    @Test func otherTagsAndCommentsAreDropped() {
        let shown = text(MarkdownDocument.blocks("<p align=\"center\"><span>kept</span></p>\n<!-- gone\n```\n-->\nend"))
        #expect(shown == "kept\nend")
    }

    @Test func htmlInCodeStays() throws {
        #expect(try text([only("```\n<b>x</b> <!-- y -->\n```")]) == "<b>x</b> <!-- y -->")
        #expect(try text([only("`<details>` stays")]) == "<details> stays")
        #expect(try text([only("    <b>indented</b>")]) == "<b>indented</b>")
    }

    @Test func listsWithLevels() throws {
        guard case .list(let outer) = try only("- a\n  - b"), case .list(let inner) = outer.first?.blocks.last else {
            return try fail()
        }
        #expect(outer.count == 1 && text(inner.flatMap(\.blocks)) == "b")
    }

    @Test func orderedList() throws {
        guard case .list(let items) = try only("3. a\n4. b") else { return try fail() }
        #expect(items.map(\.ordinal) == [3, 4])
    }

    @Test func taskList() throws {
        guard case .list(let items) = try only("- [x] a\n- [ ] b\n- c") else { return try fail() }
        #expect(items.map(\.isDone) == [true, false, nil])
        #expect(text(items.flatMap(\.blocks)) == "a\nb\nc")
    }

    @Test func quote() throws {
        guard case .quote(let blocks) = try only("> a\n> b") else { return try fail() }
        #expect(text(blocks) == "a\nb")
    }

    @Test(arguments: MarkdownNote.allCases)
    func note(kind: MarkdownNote) throws {
        guard case .note(let found, let blocks) = try only("> [!\(kind.rawValue.uppercased())]\n> body") else {
            return try fail()
        }
        #expect(found == kind && text(blocks) == "body")
    }

    @Test func aMarkerWithTextOnItsLineIsNoNote() throws {
        guard case .quote = try only("> [!NOTE] body") else { return try fail() }
    }

    @Test func codeBlock() throws {
        guard case .code(let code) = try only("```swift\nlet a = 1\n\nlet b = 2\n```") else { return try fail() }
        #expect(code == "let a = 1\n\nlet b = 2")
    }

    @Test func table() throws {
        guard case .table(let columns, let header, let rows) = try only("|a|b|\n|:-|-:|\n|1||") else {
            return try fail()
        }
        #expect(columns == [.left, .right])
        #expect(header.map { String($0.characters) } == ["a", "b"])
        #expect(rows.map { $0.map { String($0.characters) } } == [["1", ""]])
    }

    @Test func separator() {
        #expect(text(MarkdownDocument.blocks("a\n\n---\n\nb")) == "a\n---\nb")
    }

    @Test func detailsWithSummaryNestedAndInANote() throws {
        let source = "<details>\n<summary><b>More</b></summary>\n\nin\n<details open><summary>Deep</summary>x</details>\n</details>"
        guard case .details(let summary, false, let blocks) = try only(source),
            case .details(_, true, let inner) = blocks.last
        else { return try fail() }
        #expect(summary.map { String($0.characters) } == "More")
        #expect(text(blocks) == "in\nDeep x" && text(inner) == "x")
        guard case .note(_, let body) = try only("> [!WARNING]\n> w\n> <details><summary>s</summary>\n> y\n> </details>"),
            case .details = body.last
        else { return try fail() }
    }

    @Test(arguments: [
        "[x](javascript:alert(1))", "[x](JavaScript:alert(1))", "[x](file:///etc/hosts)", "[x](data:text/html,a)",
        "[x](gitvane://pair?v=1)", "[x](mailto:a@example.org)", "[x](tel:123)", "[x](/relative)", "[x](#anchor)",
        "[x](&#106;avascript:alert(1))", "![x](file:///a.png)", "<img src=\"javascript:alert(1)\" alt=\"x\">",
        "<a@example.org>", "[x](https://bank.example@evil.example/)", "[x](https://a:b@example.org)",
        "<a href=\"https://@example.org\">x</a>",
    ])
    func otherSchemesAreRefused(source: String) {
        #expect(links(source).isEmpty)
        #expect(!text(MarkdownDocument.blocks(source)).isEmpty)
    }

    @Test func webLinksAndPicturesBecomeLinks() {
        #expect(links("[a](https://example.org/a) http://example.org/b") == ["https://example.org/a", "http://example.org/b"])
        #expect(links("![alt](https://example.org/p.png)") == ["https://example.org/p.png"])
        #expect(links("<img alt='p' src='https://example.org/q.png'>") == ["https://example.org/q.png"])
        #expect(text(MarkdownDocument.blocks("![](https://example.org/p.png)")) == "Picture")
    }

    @Test func invisibleCharactersNeverComeThrough() {
        #expect(text(MarkdownDocument.blocks("a\u{202e}b &#x202E;c\u{e000}d")) == "ab cd")
    }

    @Test(arguments: [
        String(repeating: "- ", count: 13) + "deep",
        (0..<13).map { String(repeating: "  ", count: $0) + "- level" }.joined(separator: "\n") + " deep",
        String(repeating: "> ", count: 24) + "deep",
        String(repeating: "<details><summary>s</summary>\n\n", count: 25) + "deep",
        String(repeating: "<details><summary>s</summary>\n\n", count: 20) + "> > > > > deep",
    ])
    func deeplyNestedTextStaysAsPlainText(source: String) throws {
        #expect(try text([only(source)]) == source)
    }

    @Test(arguments: [
        "a &#xE010; b", "a &#57362; b", "&#xE011;a b", "a &#xE021;b", "<img alt='a &#xE012; b' src='https://example.org/p.png'>",
    ])
    func aWrittenMarkHidesNoText(source: String) throws {
        #expect(try text([only(source)]) == source)
    }

    @Test func thePreviewIsOneLineOfPlainText() {
        let source = "## **Title**\n\n> [!WARNING]\n> two `lines`\n> here\n\n- [x] [done](https://example.org)"
        #expect(MarkdownDocument.preview(source) == "Title two lines here done")
        #expect(MarkdownDocument.preview(String(repeating: "word ", count: 100)).count == 201)
    }

    @Test(arguments: [
        "**never closed <b>bold", "<details><summary>open", "```\nno end", "<!-- no end", "[x](", "</details></b>",
        "[a]: https://example.org",
    ])
    func brokenTextIsNeverLost(source: String) {
        let shown = text(MarkdownDocument.blocks(source)).trimmingCharacters(in: .whitespacesAndNewlines)
        #expect(!shown.isEmpty)
    }

    @Test(arguments: [
        "a ", "[", "`", "` ``", "<", "<!--", "<b", "<a x='", "> ", "- ", "*a **", "| a ", "<details>", "![",
        "|a|\n|-|\n", "- a\n",
    ])
    func veryLongInputEndsWithinASecond(piece: String) {
        let source = String(repeating: piece, count: 1_000_000 / piece.count)
        let started = ContinuousClock.now
        let blocks = MarkdownDocument.blocks(source)
        #expect(ContinuousClock.now - started < .seconds(1))
        #expect(!blocks.isEmpty)
    }

    private func fail(_ location: SourceLocation = #_sourceLocation) throws {
        Issue.record("unexpected block", sourceLocation: location)
    }
}
