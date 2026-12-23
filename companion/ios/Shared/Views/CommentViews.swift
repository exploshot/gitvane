import SwiftUI

struct CommentRow: View {
    let host: HostModel
    let review: ReviewReference
    let comment: CompanionReviewComment

    var body: some View {
        let isFolded = host.isFolded(comment, in: review)
        VStack(alignment: .leading, spacing: 0) {
            Button {
                host.fold([comment], in: review, !isFolded)
            } label: {
                header(isFolded: isFolded)
            }
            .buttonStyle(.plain)
            .accessibilityValue(Text(isFolded ? .markdownCollapsed : .markdownExpanded))
            if !isFolded { MarkdownText(comment.body) }
        }
        .padding(.bottom, Spacing.small)
        .accessibilityElement(children: .contain)
    }

    private func header(isFolded: Bool) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: Spacing.medium) {
            VStack(alignment: .leading, spacing: Spacing.small) {
                HStack(spacing: Spacing.medium) {
                    HostLine(comment.author).font(.footnote.weight(.semibold))
                    if comment.resolved == true { Pill(text: .commentResolved, tone: Palette.success) }
                }
                if let path = comment.path {
                    HostLine(comment.line.map { "\(path):\($0)" } ?? path)
                        .font(.caption.monospaced())
                        .foregroundStyle(Palette.muted)
                }
                if isFolded { CommentPreview(source: comment.body) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Image(systemName: isFolded ? "chevron.right" : "chevron.down")
                .font(.caption.weight(.semibold))
                .foregroundStyle(Palette.muted)
                .accessibilityHidden(true)
        }
        .padding(.top, Spacing.medium)
        .padding(.bottom, Spacing.small)
        .frame(minHeight: Spacing.touch, alignment: .top)
        .contentShape(.rect)
    }
}

private struct CommentPreview: View {
    let source: String
    @State private var shown: String?

    var body: some View {
        Text(verbatim: shown ?? " ")
            .font(.callout)
            .foregroundStyle(Palette.muted)
            .lineLimit(1)
            .task(id: source) {
                let text = source
                shown = await Task.detached { MarkdownDocument.preview(text) }.value
            }
    }
}
