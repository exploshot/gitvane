import SwiftUI

struct FileDiffView: View {
    let host: HostModel
    @State private var model: FileDiffModel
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
        .safeAreaInset(edge: .bottom, spacing: 0) {
            ActionBar {
                WideButton(title: .diffPrevious, role: .secondary) { model.step(-1) }
                    .disabled(!model.hasPrevious)
                WideButton(title: .diffNext, role: .secondary) { model.step(1) }
                    .disabled(!model.hasNext)
            }
        }
        .navigationTitle(Text(.diffPosition(model.index + 1, model.reference.files.count)))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarVisibility(.hidden, for: .tabBar)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Toggle(isOn: $wraps) {
                    Label { Text(.diffWrap) } icon: { Image(systemName: "text.word.spacing") }
                }
                .toggleStyle(.button)
            }
        }
        .task(id: LoadKey(index: model.index, isConnected: host.isConnected)) {
            guard host.isConnected else { return }
            await model.load(over: host.connection)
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
            await host.refreshSummary(model.reference.review)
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
        ForEach(Array(comments.ofFile.enumerated()), id: \.offset) { _, shown in
            DiffCommentBlock(host: host, review: model.reference.review, shown: shown, width: visible)
        }
        if let note = note(of: file) {
            Text(note)
                .font(.callout)
                .foregroundStyle(Palette.muted)
                .padding(Spacing.page)
                .frame(width: visible, alignment: .leading)
        }
        ForEach(Array(file.lines.enumerated()), id: \.offset) { index, line in
            DiffRow(line: line, digits: layout.digits, characterWidth: characterWidth, wraps: wraps)
            ForEach(Array((comments.atRow[index] ?? []).enumerated()), id: \.offset) { _, shown in
                DiffCommentBlock(host: host, review: model.reference.review, shown: shown, width: visible)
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
                DiffCommentBlock(host: host, review: model.reference.review, shown: shown, width: visible)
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

private struct DiffCommentBlock: View {
    let host: HostModel
    let review: ReviewReference
    let shown: CompanionFileComment
    let width: CGFloat

    var body: some View {
        CommentRow(host: host, review: review, comment: shown.comment)
            .padding(.horizontal, Spacing.large)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Palette.surface, in: .rect(cornerRadius: Spacing.medium))
            .overlay { RoundedRectangle(cornerRadius: Spacing.medium).stroke(Palette.border) }
            .padding(.horizontal, Spacing.medium)
            .padding(.vertical, Spacing.small)
            .frame(width: width)
    }
}
