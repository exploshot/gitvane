import SwiftUI

struct CommentWriting {
    let head: String
    let endsThread: Bool
    let open: (WriteTarget) -> Void
}

struct CommentRow: View {
    let host: HostModel
    let review: ReviewReference
    let comment: CompanionReviewComment
    var writing: CommentWriting?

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
            if !isFolded {
                MarkdownText(comment.body)
                if let writing { actions(writing) }
            }
        }
        .padding(.bottom, Spacing.small)
        .accessibilityElement(children: .contain)
    }

    @ViewBuilder
    private func actions(_ writing: CommentWriting) -> some View {
        let thread = writing.endsThread ? comment.thread : nil
        let replies = thread != nil && comment.canReply
        let resolves = thread != nil && comment.canResolve
        let id = comment.canEdit || comment.canDelete ? comment.id : nil
        if replies || resolves || id != nil {
            HStack(spacing: Spacing.large) {
                if let thread, replies {
                    action(.commentReply) {
                        writing.open(WriteTarget(review, head: writing.head, target: .reply(thread: thread)))
                    }
                }
                if let thread, resolves {
                    let isResolved = comment.resolved == true
                    action(isResolved ? .commentReopen : .commentResolve) {
                        Task {
                            _ = await host.write(
                                .resolve(thread: thread, resolved: !isResolved), on: review,
                                head: writing.head, reason: .ownerResolve)
                        }
                    }
                }
                Spacer(minLength: 0)
                if let id { menu(id, writing) }
            }
            .disabled(host.isActing || !host.isConnected)
        }
    }

    private func action(_ title: LocalizedStringResource, run: @escaping () -> Void) -> some View {
        Button(action: run) {
            Text(title)
                .font(.callout.weight(.medium))
                .frame(minHeight: Spacing.touch)
                .contentShape(.rect)
        }
        .buttonStyle(.borderless)
    }

    private func menu(_ id: String, _ writing: CommentWriting) -> some View {
        let edit: () -> Void = {
            writing.open(
                WriteTarget(review, head: writing.head, target: .edit(comment: id), initial: comment.body))
        }
        let delete: () async -> Bool = {
            await host.write(
                .delete(comment: id), on: review, head: writing.head, reason: .ownerDeleteComment)
        }
        return CommentMenu(
            edit: comment.canEdit ? edit : nil, delete: comment.canDelete ? delete : nil)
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
