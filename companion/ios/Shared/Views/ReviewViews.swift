import SwiftUI

struct ReviewsView: View {
    let host: HostModel

    var body: some View {
        let shown = host.snapshot.repositories.filter { host.snapshot.reviews[$0.id]?.isEmpty == false }
        List(shown, id: \.id) { repository in
            Section {
                ForEach(host.snapshot.reviews[repository.id] ?? [], id: \.number) { review in
                    let reference = ReviewReference(repository: repository.id, number: review.number)
                    NavigationLink(value: Destination.review(reference)) { ReviewRow(review: review) }
                }
                .surfaceRow()
            } header: {
                HostLine(repository.name)
            }
        }
        .page()
        .overlay {
            if shown.isEmpty {
                if host.snapshot.takenAt == nil, !host.isConnected {
                    EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
                } else {
                    EmptyNote(title: .reviewsEmpty, symbol: "text.bubble", detail: .reviewsEmptyDetail)
                }
            }
        }
        .navigationTitle(Text(.tabReviews))
        .refreshable { await load() }
        .task(id: host.isConnected) { await load() }
    }

    private func load() async {
        if host.snapshot.repositories.isEmpty { await host.refresh() }
        await host.refreshReviews()
    }
}

private struct ReviewRow: View {
    let review: CompanionReview

    var body: some View {
        EntryRow(
            context: "#\(review.number)",
            date: review.updatedAtSeconds.map { Date(timeIntervalSince1970: Double($0)) },
            title: HostText.line(review.title)
        ) {
            Pill(text: review.state.label, tone: review.state.tone)
            if review.state == .open, let decision = review.decision {
                Pill(text: decision.label, tone: decision.tone)
            }
        }
    }
}

struct ReviewView: View {
    let host: HostModel
    let reference: ReviewReference
    @State private var shown: CompanionReviewSummary?
    @State private var decision: ReviewDraft?
    @State private var hasRead = false

    var body: some View {
        List {
            if let shown {
                if !isCurrent { StaleSection(current: true) { self.shown = latest } }
                overview(shown)
                files(shown)
                comments(shown)
            }
        }
        .page()
        .overlay {
            if shown == nil {
                if host.isConnected, !hasRead {
                    ProgressView()
                } else {
                    EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
                }
            }
        }
        .navigationTitle(Text(verbatim: "#\(reference.number)"))
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task(id: host.isConnected) { await load() }
        .task(id: FilesWait(isWaiting: shown?.filesLoading == true, isConnected: host.isConnected)) {
            await waitForFiles()
        }
        .toolbarVisibility(.hidden, for: .tabBar)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if let shown, shown.review.state == .open {
                ActionBar {
                    WideButton(title: .requestChanges, role: .dangerous) {
                        decision = ReviewDraft(approve: false, summary: shown)
                    }
                    if !shown.filesLoading, latest?.filesLoading != true {
                        WideButton(title: .approve, role: .primary, isBusy: host.isActing) {
                            decision = ReviewDraft(approve: true, summary: shown)
                        }
                    }
                }
                .disabled(!host.isConnected || !isCurrent || host.isActing)
            }
        }
        .sheet(item: $decision) { draft in
            ReviewDecisionView(host: host, reference: reference, draft: draft)
        }
    }

    private struct FilesWait: Equatable {
        let isWaiting: Bool
        let isConnected: Bool
    }

    private static let firstPause = Duration.seconds(3)
    private static let longestPause = Duration.seconds(30)

    private func waitForFiles() async {
        guard shown?.filesLoading == true else { return }
        var pause = Self.firstPause
        while host.isConnected, latest?.filesLoading == true {
            do { try await Task.sleep(for: pause) } catch { return }
            await load(reports: false)
            pause = min(pause * 2, Self.longestPause)
        }
    }

    private var latest: CompanionReviewSummary? { host.summaries[reference] }

    private var isCurrent: Bool { shown?.head == latest?.head }

    private func load(reports: Bool = true) async {
        await host.refreshSummary(reference, reports: reports)
        if shown == nil || isCurrent { shown = latest }
        hasRead = true
    }

    private func overview(_ summary: CompanionReviewSummary) -> some View {
        Section {
            VStack(alignment: .leading, spacing: Spacing.medium) {
                HostLine(summary.review.title).font(.title3.weight(.semibold))
                HStack(spacing: Spacing.medium) {
                    Pill(text: summary.review.state.label, tone: summary.review.state.tone)
                    if let decision = summary.review.decision {
                        Pill(text: decision.label, tone: decision.tone)
                    }
                }
            }
            .padding(.vertical, Spacing.small)
            if let author = summary.review.author {
                Fact(label: .factAuthor, value: HostText.line(author))
            }
            Fact(label: .factRepository, value: host.snapshot.repositoryName(reference.repository))
            Fact(label: .factCommit, value: HostText.commit(summary.head), isCode: true)
            if let description = summary.description {
                MarkdownText(description)
            }
        }
        .surfaceRow()
    }

    @ViewBuilder
    private func files(_ summary: CompanionReviewSummary) -> some View {
        if summary.filesLoading {
            Section {
                Label { Text(.filesLoading) } icon: { Image(systemName: "hourglass") }
                    .font(.callout)
                    .foregroundStyle(Palette.muted)
            }
            .surfaceRow()
        } else {
            fileList(summary)
        }
    }

    private func fileList(_ summary: CompanionReviewSummary) -> some View {
        Section {
            ForEach(Array(summary.files.enumerated()), id: \.offset) { index, file in
                NavigationLink(value: Destination.file(destination(of: index, in: summary))) {
                    VStack(alignment: .leading, spacing: Spacing.hairline) {
                        Text(verbatim: HostText.revealed(file.path)).font(.footnote.monospaced())
                        HStack(spacing: Spacing.medium) {
                            Text(file.kind.label).foregroundStyle(Palette.muted)
                            LineCounts(additions: file.additions, deletions: file.deletions)
                        }
                        .font(.caption)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        } header: {
            Text(.reviewFiles(Int(clamping: summary.fileCount)))
        } footer: {
            if summary.files.count < summary.fileCount {
                Text(.listShortened(summary.files.count, Int(clamping: summary.fileCount)))
            }
        }
        .surfaceRow()
    }

    private func destination(of index: Int, in summary: CompanionReviewSummary) -> ReviewFileReference {
        ReviewFileReference(review: reference, head: summary.head, files: summary.files, index: index)
    }

    private func comments(_ summary: CompanionReviewSummary) -> some View {
        Section {
            if summary.comments.isEmpty {
                Text(.commentsEmpty).font(.callout).foregroundStyle(Palette.muted)
            }
            ForEach(Array(summary.comments.enumerated()), id: \.offset) { _, comment in
                CommentRow(comment: comment)
            }
        } header: {
            Text(.reviewComments(Int(clamping: summary.commentCount)))
        } footer: {
            if summary.comments.count < summary.commentCount {
                Text(.listShortened(summary.comments.count, Int(clamping: summary.commentCount)))
            }
        }
        .surfaceRow()
    }
}

struct CommentRow: View {
    let comment: CompanionReviewComment

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
            HStack(spacing: Spacing.medium) {
                HostLine(comment.author).font(.footnote.weight(.semibold))
                if comment.resolved == true { Pill(text: .commentResolved, tone: Palette.success) }
                Spacer()
            }
            if let path = comment.path {
                HostLine(comment.line.map { "\(path):\($0)" } ?? path)
                    .font(.caption.monospaced())
                    .foregroundStyle(Palette.muted)
            }
            MarkdownText(comment.body)
        }
        .padding(.vertical, Spacing.small)
        .accessibilityElement(children: .contain)
    }
}

struct ReviewDraft: Identifiable {
    let approve: Bool
    let head: String
    let shownFiles: Int
    let fileCount: Int

    init(approve: Bool, summary: CompanionReviewSummary) {
        self.approve = approve
        head = summary.head
        shownFiles = summary.files.count
        fileCount = Int(clamping: summary.fileCount)
    }

    var id: Bool { approve }
}

private struct ReviewDecisionView: View {
    let host: HostModel
    let reference: ReviewReference
    let draft: ReviewDraft
    @State private var text = ""
    @State private var problem: String?
    @FocusState private var isTyping: Bool
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                if isShortened {
                    Section {
                        Label { Text(.filesShortened(draft.shownFiles, draft.fileCount)) } icon: {
                            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Palette.warning)
                        }
                    }
                    .surfaceRow()
                }
                Section {
                    TextField(text: $text, axis: .vertical) {
                        Text(draft.approve ? .reviewCommentOptional : .reviewCommentNeeded)
                    }
                    .lineLimit(5...12)
                    .focused($isTyping)
                } footer: {
                    if !ActionText.fits(text) {
                        Text(.textTooLong).foregroundStyle(Palette.danger)
                    } else {
                        Text(.reviewDecisionPublic)
                    }
                }
                .surfaceRow()
                if let problem {
                    Section {
                        Label { Text(verbatim: problem) } icon: {
                            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Palette.danger)
                        }
                    }
                    .surfaceRow()
                }
            }
            .page()
            .navigationTitle(Text(draft.approve ? .approveReview : .requestChanges))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Text(.cancel) }
                }
            }
            .safeAreaInset(edge: .bottom) {
                WideButton(
                    title: draft.approve ? .approve : .requestChanges,
                    role: draft.approve ? .primary : .dangerous, isBusy: host.isActing, action: submit
                )
                .disabled(!isReady || host.isActing || !host.isConnected)
                .padding(Spacing.page)
            }
        }
        .presentationDetents(isShortened ? [.large] : [.medium, .large])
        .interactiveDismissDisabled(host.isActing)
        .modifier(LockCover(asksOwner: host.isAskingOwner))
        .onAppear { isTyping = !draft.approve }
    }

    private var isShortened: Bool {
        draft.approve && draft.shownFiles < draft.fileCount
    }

    private var isReady: Bool {
        draft.approve ? ActionText.fits(text) : ActionText.isSendable(text)
    }

    private func submit() {
        let decision = CompanionReviewDecision(
            repository: reference.repository, number: reference.number, head: draft.head,
            approve: draft.approve, body: ActionText.trimmed(text))
        problem = nil
        isTyping = false
        let earlier = host.notice
        Task {
            let reason: LocalizedStringResource =
                draft.approve ? .ownerApproveReview : .ownerRequestChanges
            if await host.perform(.submitReviewDecision(decision), reason: reason) {
                dismiss()
            } else if let notice = host.notice, notice != earlier, notice.isProblem {
                problem = notice.text
                host.notice = nil
            }
        }
    }
}
