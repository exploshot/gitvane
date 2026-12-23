import SwiftUI

struct MarkdownBlocks: View {
    let blocks: [MarkdownBlock]
    var level = 0
    var spacing = Spacing.medium

    var body: some View {
        VStack(alignment: .leading, spacing: spacing) {
            ForEach(blocks.indices, id: \.self) { index in
                MarkdownBlockView(block: blocks[index], level: level)
            }
        }
    }
}

private struct MarkdownBlockView: View {
    let block: MarkdownBlock
    let level: Int

    var body: some View {
        switch block {
        case .paragraph(let text):
            Text(text).fixedSize(horizontal: false, vertical: true)
        case .heading(let depth, let text):
            heading(depth, text)
        case .code(let code):
            MarkdownCode(code: code)
        case .list(let items):
            VStack(alignment: .leading, spacing: Spacing.small) {
                ForEach(items.indices, id: \.self) { index in
                    MarkdownListRow(item: items[index], level: level)
                }
            }
        case .quote(let blocks):
            MarkdownBlocks(blocks: blocks, level: level)
                .foregroundStyle(Palette.muted)
                .modifier(MarkdownBar(tone: Palette.border))
        case .note(let note, let blocks):
            VStack(alignment: .leading, spacing: Spacing.small) {
                HStack(spacing: Spacing.medium) {
                    Image(systemName: note.symbol).accessibilityHidden(true)
                    Text(note.title).accessibilityAddTraits(.isHeader)
                }
                .font(.callout.weight(.semibold))
                .foregroundStyle(note.tone)
                MarkdownBlocks(blocks: blocks, level: level)
            }
            .modifier(MarkdownBar(tone: note.tone))
        case .table(let alignments, let header, let rows):
            MarkdownTable(alignments: alignments, header: header, rows: rows)
        case .rule:
            Rectangle().fill(Palette.border).frame(height: Spacing.hairline)
                .padding(.vertical, Spacing.small)
                .accessibilityHidden(true)
        case .details(let summary, let isExpanded, let blocks):
            MarkdownDetails(summary: summary, blocks: blocks, level: level, isOpen: isExpanded)
        }
    }

    private func heading(_ depth: Int, _ text: AttributedString) -> some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
            Text(text)
                .font(depth == 1 ? .title2 : depth == 2 ? .title3 : depth == 3 ? .headline : .subheadline)
                .fontWeight(.semibold)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            if depth <= 2 {
                Rectangle().fill(Palette.border).frame(height: 1).accessibilityHidden(true)
            }
        }
        .padding(.top, Spacing.small)
    }
}

private struct MarkdownBar: ViewModifier {
    let tone: Color

    func body(content: Content) -> some View {
        content
            .padding(.leading, Spacing.large)
            .frame(maxWidth: .infinity, alignment: .leading)
            .overlay(alignment: .leading) {
                Capsule().fill(tone).frame(width: Spacing.small)
            }
    }
}

private struct MarkdownListRow: View {
    let item: MarkdownItem
    let level: Int
    @ScaledMetric(relativeTo: .callout) private var markerWidth = 18.0

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Spacing.small) {
            marker.frame(minWidth: markerWidth, alignment: .trailing)
            MarkdownBlocks(blocks: item.blocks, level: level + 1, spacing: Spacing.small)
        }
    }

    @ViewBuilder private var marker: some View {
        if let isDone = item.isDone {
            Image(systemName: isDone ? "checkmark.square.fill" : "square")
                .foregroundStyle(isDone ? Palette.accent : Palette.muted)
                .accessibilityLabel(Text(isDone ? .markdownTaskDone : .markdownTaskOpen))
        } else if let ordinal = item.ordinal {
            Text(verbatim: "\(ordinal).").monospacedDigit()
        } else {
            Text(verbatim: level == 0 ? "•" : level == 1 ? "◦" : "\u{25aa}\u{fe0e}")
        }
    }
}

private struct MarkdownCode: View {
    let code: String

    var body: some View {
        ScrollView(.horizontal) {
            Text(verbatim: code)
                .font(.footnote.monospaced())
                .typesettingLanguage(.code)
                .fixedSize()
                .padding(Spacing.large)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.sunken, in: .rect(cornerRadius: Spacing.medium))
    }
}

private struct MarkdownTable: View {
    let alignments: [PresentationIntent.TableColumn.Alignment]
    let header: [AttributedString]
    let rows: [[AttributedString]]
    @ScaledMetric(relativeTo: .callout) private var columnWidth = 220.0

    var body: some View {
        ScrollView(.horizontal) {
            Grid(horizontalSpacing: 0, verticalSpacing: 0) {
                GridRow {
                    ForEach(header.indices, id: \.self) { column in
                        cell(header[column], column).fontWeight(.semibold).background(Palette.sunken)
                    }
                }
                ForEach(rows.indices, id: \.self) { row in
                    GridRow {
                        ForEach(rows[row].indices, id: \.self) { column in
                            cell(rows[row][column], column)
                        }
                    }
                }
            }
            .border(Palette.border)
        }
        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
    }

    private func cell(_ text: AttributedString, _ column: Int) -> some View {
        let alignment: Alignment =
            switch alignments[column] {
            case .center: .center
            case .right: .trailing
            default: .leading
            }
        return CappedWidth(limit: columnWidth) { Text(text) }
            .padding(.horizontal, Spacing.medium)
            .padding(.vertical, Spacing.small)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: alignment)
            .border(Palette.border, width: 0.5)
    }
}

private struct CappedWidth: Layout {
    let limit: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        subviews.first?.sizeThatFits(ProposedViewSize(width: limit, height: nil)) ?? .zero
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(width: bounds.width, height: nil))
    }
}

private struct MarkdownDetails: View {
    let summary: AttributedString?
    let blocks: [MarkdownBlock]
    let level: Int
    @State var isOpen: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
            Button {
                isOpen.toggle()
            } label: {
                HStack(alignment: .firstTextBaseline, spacing: Spacing.medium) {
                    Image(systemName: isOpen ? "chevron.down" : "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Palette.muted)
                        .accessibilityHidden(true)
                    Text(summary ?? AttributedString(localized: .markdownDetails))
                        .multilineTextAlignment(.leading)
                }
                .frame(maxWidth: .infinity, minHeight: Spacing.touch, alignment: .leading)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityValue(Text(isOpen ? .markdownExpanded : .markdownCollapsed))
            if isOpen {
                MarkdownBlocks(blocks: blocks, level: level)
                    .padding(.leading, Spacing.medium)
            }
        }
    }
}

extension MarkdownNote {
    var title: LocalizedStringResource {
        switch self {
        case .note: .markdownNote
        case .tip: .markdownTip
        case .important: .markdownImportant
        case .warning: .markdownWarning
        case .caution: .markdownCaution
        }
    }

    var symbol: String {
        switch self {
        case .note: "info.circle"
        case .tip: "lightbulb"
        case .important: "exclamationmark.bubble"
        case .warning: "exclamationmark.triangle"
        case .caution: "exclamationmark.octagon"
        }
    }

    var tone: Color {
        switch self {
        case .note: Palette.info
        case .tip: Palette.success
        case .important: Palette.accent
        case .warning: Palette.warning
        case .caution: Palette.danger
        }
    }
}
