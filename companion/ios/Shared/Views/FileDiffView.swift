import SwiftUI

struct FileDiffView: View {
    let host: HostModel
    @State private var model: FileDiffModel
    @State private var writing: WriteTarget?
    @State private var submitting: SubmitStart?
    @State private var rangeStart: Int?
    @Environment(\.dismiss) private var dismiss
    @AppStorage("diffWraps") private var wraps = true
    @ScaledMetric(relativeTo: .caption) private var characterWidth: CGFloat = 7.4

    init(host: HostModel, reference: ReviewFileReference) {
        self.host = host
        _model = State(initialValue: FileDiffModel(reference))
    }

    private struct LoadKey: Equatable {
        let index: Int
        let isConnected: Bool
    }

    var body: some View {
        GeometryReader { space in
            ScrollView(wraps ? .vertical : [.vertical, .horizontal]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if let file = model.file, let layout = model.layout {
                        content(file, layout: layout, visible: space.size.width)
                    }
                }
                .frame(width: width(visible: space.size.width), alignment: .leading)
                .frame(minHeight: space.size.height, alignment: .topLeading)
            }
            .id(model.index)
        }
        .overlay { placeholder }
        .background(Palette.background)
        .safeAreaInset(edge: .top, spacing: 0) { header }
        .safeAreaInset(edge: .bottom, spacing: 0) { bars }
        .sheet(item: $writing) { target in
            WriteSheet(host: host, target: target)
        }
        .sheet(item: $submitting) { start in
            if let review = model.reference.review {
                SubmitSheet(host: host, reference: review, start: start)
            }
        }
        .onChange(of: model.index) { rangeStart = nil }
        .onChange(of: summary?.comments) {
            Task {
                do { try await model.refreshComments(over: host.connection) } catch { host.report(error) }
            }
        }
        .navigationTitle(Text(.diffPosition(model.index + 1, model.reference.files.count)))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarVisibility(.hidden, for: .tabBar)
        .toolbar {
            if let history = model.history {
                ToolbarItem(placement: .topBarTrailing) {
                    NavigationLink(value: Destination.fileHistory(history)) {
                        Label { Text(.fileHistoryTitle) } icon: { Image(systemName: "clock.arrow.circlepath") }
                    }
                }
            }
            ToolbarItem(placement: .topBarTrailing) {
                Toggle(isOn: $wraps) {
                    Label { Text(.diffWrap) } icon: { Image(systemName: "text.word.spacing") }
                }
                .toggleStyle(.button)
            }
        }
        .task(id: LoadKey(index: model.index, isConnected: host.isConnected)) {
            guard host.isConnected else { return }
            if let review = model.reference.review, summary == nil {
                await host.refreshSummary(review, reports: false)
            }
            await model.load(over: host.connection)
        }
    }

    private var summary: CompanionReviewSummary? {
        model.reference.review.flatMap { host.summaries[$0] }
    }

    private var isWritable: Bool {
        summary?.writing != nil && summary?.head == model.reference.head
    }

    @ViewBuilder
    private var bars: some View {
        VStack(spacing: 0) {
            if let summary, summary.pendingCount > 0, rangeStart == nil {
                ActionBar {
                    WideButton(title: .reviewBar(summary.pendingCount), role: .primary) {
                        submitting = SubmitStart(.comment, summary: summary)
                    }
                    .disabled(!host.isConnected || host.isActing || !isWritable)
                }
            }
            ActionBar {
                if let rangeStart {
                    WideButton(title: .cancel, role: .secondary) { self.rangeStart = nil }
                    WideButton(title: .commentOnLines, role: .primary) {
                        comment(from: rangeStart, to: rangeStart)
                    }
                } else {
                    WideButton(title: .diffPrevious, role: .secondary) { model.step(-1) }
                        .disabled(!model.hasPrevious)
                    WideButton(title: .diffNext, role: .secondary) { model.step(1) }
                        .disabled(!model.hasNext)
                }
            }
        }
    }

    private func comment(from first: Int, to other: Int) {
        guard let review = model.reference.review, let file = model.file,
            let selection = LineSelection(path: file.path, lines: file.lines, from: first, to: other)
        else { return }
        rangeStart = nil
        writing = WriteTarget(
            review, head: model.reference.head, target: .lines(selection.anchor),
            quoted: Array(file.lines[selection.rows]))
    }

    private func unsentRows(of file: CompanionFileDiff) -> Set<Int> {
        guard let review = model.reference.review else { return [] }
        return Set(
            host.unsent.keys.compactMap { key in
                guard key.repository == review.repository, key.number == review.number,
                    case .lines(let anchor) = key.target, anchor.path == file.path
                else { return nil }
                return anchor.row(in: file.lines)
            })
    }

    private func pendingRows(of file: CompanionFileDiff) -> [Int: [CompanionDraftComment]] {
        var rows: [Int: [CompanionDraftComment]] = [:]
        for comment in summary?.pending ?? [] where comment.anchor.path == file.path {
            if let row = comment.anchor.row(in: file.lines) { rows[row, default: []].append(comment) }
        }
        return rows
    }

    @ViewBuilder
    private func row(_ index: Int, _ line: CompanionDiffLine, _ layout: DiffLayout, unsent: Set<Int>)
        -> some View
    {
        let row = DiffRow(
            line: line, digits: layout.digits, characterWidth: characterWidth, wraps: wraps,
            isSelected: rangeStart == index, hasUnsentText: unsent.contains(index))
        if isWritable, line.kind != .hunk {
            row
                .contentShape(.rect)
                .onTapGesture { comment(from: rangeStart ?? index, to: index) }
                .onLongPressGesture { rangeStart = index }
                .accessibilityAddTraits(.isButton)
                .accessibilityAction { comment(from: rangeStart ?? index, to: index) }
                .accessibilityActions {
                    Button { rangeStart = index } label: { Text(.commentRangeStart) }
                    if let rangeStart {
                        Button { comment(from: rangeStart, to: index) } label: { Text(.commentRangeEnd) }
                    } else {
                        Button { comment(from: index, to: index) } label: { Text(.commentLine) }
                    }
                }
        } else {
            row
        }
    }

    @ViewBuilder
    private func block(_ shown: CompanionFileComment, endsThread: Bool, width: CGFloat) -> some View {
        if let review = model.reference.review {
            DiffCommentBlock(width: width) {
                CommentRow(
                    host: host, review: review, comment: shown.comment,
                    writing: isWritable
                        ? CommentWriting(head: model.reference.head, endsThread: endsThread) {
                            writing = $0
                        }
                        : nil)
            }
        }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: Spacing.hairline) {
            Text(verbatim: HostText.revealed(model.path))
                .font(.footnote.monospaced().weight(.semibold))
                .lineLimit(2)
                .truncationMode(.middle)
            if let file = model.file {
                HStack(spacing: Spacing.medium) {
                    Text(file.kind.label).foregroundStyle(Palette.muted)
                    LineCounts(additions: file.additions, deletions: file.deletions)
                }
                .font(.caption)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, Spacing.page)
        .padding(.vertical, Spacing.medium)
        .background(Palette.surface, ignoresSafeAreaEdges: [])
        .overlay(alignment: .bottom) { Palette.border.frame(height: 1) }
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder
    private var placeholder: some View {
        if model.file == nil {
            if let problem = model.problem {
                ContentUnavailableView {
                    Label { Text(verbatim: problem) } icon: { Image(systemName: "exclamationmark.triangle") }
                } actions: {
                    Button { retry { await model.load(over: host.connection) } } label: { Text(.tryAgain) }
                        .disabled(!host.isConnected)
                }
            } else if host.isConnected {
                ProgressView()
            } else {
                EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
            }
        }
    }

    private func retry(_ read: @escaping () async -> Void) {
        Task {
            guard model.isOutdated else { return await read() }
            if let review = model.reference.review { await host.refreshSummary(review) }
            dismiss()
        }
    }

    private func width(visible: CGFloat) -> CGFloat {
        guard !wraps, let layout = model.layout else { return visible }
        return max(visible, CGFloat(layout.columns) * characterWidth + 2 * Spacing.page)
    }

    @ViewBuilder
    private func content(_ file: CompanionFileDiff, layout: DiffLayout, visible: CGFloat) -> some View {
        let comments = layout.comments
        let unsent = unsentRows(of: file)
        let pending = pendingRows(of: file)
        let ends = Set(file.comments.map(\.comment).threadEnds.map { file.comments[$0].comment })
        ForEach(Array(comments.ofFile.enumerated()), id: \.offset) { _, shown in
            block(shown, endsThread: ends.contains(shown.comment), width: visible)
        }
        if let note = note(of: file) {
            Text(note)
                .font(.callout)
                .foregroundStyle(Palette.muted)
                .padding(Spacing.page)
                .frame(width: visible, alignment: .leading)
        }
        ForEach(Array(file.lines.enumerated()), id: \.offset) { index, line in
            row(index, line, layout, unsent: unsent)
            ForEach(Array((comments.atRow[index] ?? []).enumerated()), id: \.offset) { _, shown in
                block(shown, endsThread: ends.contains(shown.comment), width: visible)
            }
            ForEach(pending[index] ?? [], id: \.id) { comment in
                if let review = model.reference.review {
                    DiffCommentBlock(width: visible) {
                        PendingRow(
                            host: host, reference: review, head: model.reference.head,
                            comment: comment, draft: summary?.writing?.draft
                        ) { writing = $0 }
                    }
                }
            }
        }
        if file.next != nil {
            VStack(alignment: .leading, spacing: Spacing.medium) {
                Label { Text(.diffMore) } icon: { Image(systemName: "scissors") }
                    .font(.callout)
                    .foregroundStyle(Palette.warning)
                if let problem = model.problem {
                    Text(verbatim: problem).font(.callout).foregroundStyle(Palette.danger)
                }
                WideButton(title: .diffShowMore, role: .secondary, isBusy: model.isLoading) {
                    retry { await model.loadMore(over: host.connection) }
                }
                .disabled(!host.isConnected || model.isLoading)
            }
            .padding(Spacing.page)
            .frame(width: visible)
        }
        if !comments.elsewhere.isEmpty {
            Text(.diffCommentsElsewhere)
                .font(.footnote.weight(.semibold))
                .foregroundStyle(Palette.muted)
                .padding(Spacing.page)
                .frame(width: visible, alignment: .leading)
            ForEach(Array(comments.elsewhere.enumerated()), id: \.offset) { _, shown in
                block(shown, endsThread: ends.contains(shown.comment), width: visible)
            }
        }
    }

    private func note(of file: CompanionFileDiff) -> LocalizedStringResource? {
        switch file.content {
        case .text: nil
        case .binary: .diffBinary
        case .unchanged:
            if let previous = file.previousPath {
                .diffRenamed(HostText.revealed(previous))
            } else {
                .diffUnchanged
            }
        case .omitted: .diffOmitted
        }
    }
}

struct LineCounts: View {
    let additions: UInt64?
    let deletions: UInt64?

    var body: some View {
        if let additions {
            Text(verbatim: "+\(additions)")
                .foregroundStyle(Palette.success)
                .accessibilityLabel(Text(.linesAdded(Int(clamping: additions))))
        }
        if let deletions {
            Text(verbatim: "−\(deletions)")
                .foregroundStyle(Palette.danger)
                .accessibilityLabel(Text(.linesRemoved(Int(clamping: deletions))))
        }
    }
}

private struct DiffCommentBlock<Content: View>: View {
    let width: CGFloat
    @ViewBuilder let content: Content

    var body: some View {
        content
            .padding(.horizontal, Spacing.large)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Palette.surface, in: .rect(cornerRadius: Spacing.medium))
            .overlay { RoundedRectangle(cornerRadius: Spacing.medium).stroke(Palette.border) }
            .padding(.horizontal, Spacing.medium)
            .padding(.vertical, Spacing.small)
            .frame(width: width)
    }
}
