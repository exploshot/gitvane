import SwiftUI

struct WriteTarget: Identifiable {
    let id: UnsentKey
    let review: ReviewReference
    let head: String
    var initial = ""
    var quoted: [CompanionDiffLine] = []
    var revision = ""

    init(
        _ review: ReviewReference, head: String, target: UnsentKey.Target, initial: String = "",
        quoted: [CompanionDiffLine] = [], revision: String = ""
    ) {
        id = UnsentKey(review, target)
        self.review = review
        self.head = head
        self.initial = initial
        self.quoted = quoted
        self.revision = revision
    }
}

extension WriteTarget {
    init(commentOn issue: IssueReference) {
        self.init(
            ReviewReference(repository: issue.repository, number: 0), head: "",
            target: .issueComment(tracker: issue.tracker, key: issue.key))
    }
}

struct WriteSheet: View {
    let host: HostModel
    let target: WriteTarget
    @State private var text = ""
    @FocusState private var isTyping: Bool
    @Environment(\.dismiss) private var dismiss

    @ScaledMetric(relativeTo: .caption) private var characterWidth: CGFloat = 7.4
    @ScaledMetric(relativeTo: .caption) private var quotedHeightLimit: CGFloat = 136
    @State private var quotedHeight: CGFloat = 0

    var body: some View {
        NavigationStack {
            Form {
                if !target.quoted.isEmpty { quoted }
                Section {
                    TextField(text: $text, axis: .vertical) { Text(.commentField) }
                        .lineLimit(6, reservesSpace: true)
                        .focused($isTyping)
                } footer: {
                    if !ActionText.fits(text) {
                        Text(.textTooLong).foregroundStyle(Palette.danger)
                    } else {
                        Text(footnote)
                    }
                }
                .surfaceRow()
            }
            .page()
            .navigationTitle(Text(title))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Text(.close) }
                }
            }
            .safeAreaInset(edge: .bottom) { buttons }
        }
        .presentationDetents([.large])
        .interactiveDismissDisabled(host.isActing)
        .sheetNotices(host)
        .modifier(LockCover(asksOwner: host.isAskingOwner))
        .onAppear {
            text = host.unsent[target.id]?.text ?? target.initial
            isTyping = true
        }
        .task {
            if await host.settleEarlier(target.id) {
                text = host.unsent[target.id]?.text ?? target.initial
            }
        }
        .onChange(of: text) { _, text in
            host.keep(text, initial: target.initial, for: target.id)
        }
    }

    private var quoted: some View {
        Section {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(target.quoted.enumerated()), id: \.offset) { _, line in
                        DiffRow(line: line, digits: digits, characterWidth: characterWidth, wraps: true)
                    }
                }
                .onGeometryChange(for: CGFloat.self, of: \.size.height) { quotedHeight = $0 }
            }
            .frame(height: min(quotedHeight, quotedHeightLimit))
            .listRowInsets(EdgeInsets())
        } header: {
            if case .lines(let anchor) = target.id.target {
                Text(verbatim: HostText.revealed(anchor.spot)).font(.footnote.monospaced()).textCase(nil)
            }
        }
        .surfaceRow()
    }

    private var digits: Int {
        String(target.quoted.reduce(0) { max($0, $1.oldLine ?? 0, $1.newLine ?? 0) }).count
    }

    private var title: LocalizedStringResource {
        switch target.id.target {
        case .lines, .summary, .change, .commit, .work, .agentTitle, .agentTask, .newPull: .commentOnLines
        case .reply: .commentReply
        case .edit, .draft: .commentEdit
        case .issueComment, .issueMove: .issueCommentTitle
        }
    }

    private var footnote: LocalizedStringResource {
        switch target.id.target {
        case .lines, .draft: .commentPending
        case .reply, .edit, .summary, .change, .commit, .work, .agentTitle, .agentTask, .newPull: .commentPublic
        case .issueComment, .issueMove: .issueCommentPublic
        }
    }

    @ViewBuilder
    private var buttons: some View {
        ActionBar {
            switch target.id.target {
            case .lines(let anchor):
                if host.summaries[target.review]?.writing?.commentNow == true {
                    button(.commentNow, role: .secondary, reason: .ownerComment) {
                        .comment(anchor: anchor, body: $0)
                    }
                }
                button(.addToReview, role: .primary) { .addDraft(anchor: anchor, body: $0) }
            case .reply(let thread):
                button(.commentReply, role: .primary, reason: .ownerReply) {
                    .reply(thread: thread, body: $0)
                }
            case .edit(let comment):
                button(.commentSave, role: .primary, reason: .ownerEditComment) {
                    .edit(comment: comment, body: $0)
                }
            case .draft(let comment):
                button(.commentSave, role: .primary) {
                    .editDraft(comment: comment, body: $0, revision: target.revision)
                }
            case .issueComment(let tracker, let key):
                submit(.issueCommentSend, role: .primary) {
                    await host.changeIssue(
                        .comment(body: $0),
                        on: IssueReference(repository: target.review.repository, tracker: tracker, key: key))
                }
            case .summary, .change, .issueMove, .commit, .work, .agentTitle, .agentTask, .newPull:
                EmptyView()
            }
        }
    }

    private func button(
        _ title: LocalizedStringResource, role: WideButton.Role,
        reason: LocalizedStringResource? = nil, write: @escaping (String) -> CompanionWrite
    ) -> some View {
        submit(title, role: role) {
            await host.write(
                write($0), on: target.review, head: target.head, keeping: target.id, reason: reason)
        }
    }

    private func submit(
        _ title: LocalizedStringResource, role: WideButton.Role, send: @escaping (String) async -> Bool
    ) -> some View {
        WideButton(title: title, role: role) {
            let body = ActionText.trimmed(text)
            isTyping = false
            Task {
                if await send(body) { dismiss() }
            }
        }
        .disabled(!ActionText.isSendable(text) || host.isActing || !host.isConnected)
    }
}

struct SubmitStart: Identifiable {
    let verdict: CompanionVerdict
    let head: String
    let shownFiles: Int
    let fileCount: Int

    init(_ verdict: CompanionVerdict, summary: CompanionReviewSummary) {
        self.verdict = verdict
        head = summary.head
        shownFiles = summary.files.count
        fileCount = Int(clamping: summary.fileCount)
    }

    var id: CompanionVerdict { verdict }
}

extension CompanionVerdict {
    var choice: LocalizedStringResource {
        switch self {
        case .comment: .verdictComment
        case .approve: .approve
        case .requestChanges: .verdictChanges
        }
    }

    var action: LocalizedStringResource {
        switch self {
        case .comment: .reviewSubmit
        case .approve: .approve
        case .requestChanges: .requestChanges
        }
    }

    var reason: LocalizedStringResource {
        switch self {
        case .comment: .ownerSubmitComments
        case .approve: .ownerApproveReview
        case .requestChanges: .ownerRequestChanges
        }
    }
}

private enum MergeSchedule {
    case loading, scheduled, off, unknown

    init(_ autoMerge: Bool?) {
        switch autoMerge {
        case true?: self = .scheduled
        case false?: self = .off
        case nil: self = .unknown
        }
    }

    var notice: LocalizedStringResource? {
        switch self {
        case .scheduled: .reviewApproveMerges
        case .unknown: .reviewApproveMayMerge
        case .loading, .off: nil
        }
    }
}

struct SubmitSheet: View {
    let host: HostModel
    let reference: ReviewReference
    let start: SubmitStart
    @State private var verdict = CompanionVerdict.comment
    @State private var text = ""
    @State private var schedule = MergeSchedule.loading
    @FocusState private var isTyping: Bool
    @Environment(\.dismiss) private var dismiss

    private var key: UnsentKey { UnsentKey(reference, .summary) }
    private var summary: CompanionReviewSummary? { host.summaries[reference] }
    private var pendingCount: Int { summary?.pendingCount ?? 0 }

    var body: some View {
        NavigationStack {
            Form {
                if isShortened { shortened }
                Section {
                    Picker(selection: $verdict) {
                        ForEach(verdicts, id: \.self) { Text($0.choice).tag($0) }
                    } label: {
                        Text(.reviewVerdict)
                    }
                    .pickerStyle(.segmented)
                    TextField(text: $text, axis: .vertical) {
                        Text(verdict == .requestChanges && pendingCount == 0
                            ? .reviewCommentNeeded : .reviewSummaryOptional)
                    }
                    .lineLimit(5, reservesSpace: true)
                    .focused($isTyping)
                } footer: {
                    if !ActionText.fits(text) {
                        Text(.textTooLong).foregroundStyle(Palette.danger)
                    } else if verdict == .approve, let notice = schedule.notice {
                        Text(notice).foregroundStyle(Palette.warning)
                    } else {
                        Text(.reviewDecisionPublic)
                    }
                }
                .surfaceRow()
                if let summary, pendingCount > 0 {
                    PendingSection(host: host, reference: reference, summary: summary)
                }
            }
            .page()
            .navigationTitle(Text(.reviewSubmit))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Text(.cancel) }
                }
            }
            .safeAreaInset(edge: .bottom) {
                ActionBar {
                    WideButton(
                        title: verdict.action,
                        role: verdict == .requestChanges ? .dangerous : .primary,
                        isBusy: host.isActing, action: submit
                    )
                    .disabled(!isReady || host.isActing || !host.isConnected)
                }
            }
        }
        .presentationDetents([.large])
        .interactiveDismissDisabled(host.isActing)
        .sheetNotices(host)
        .modifier(LockCover(asksOwner: host.isAskingOwner))
        .onAppear {
            verdict = start.verdict
            text = host.unsent[key]?.text ?? ""
        }
        .task {
            await readSchedule()
            if await host.settleEarlier(key) { text = host.unsent[key]?.text ?? "" }
        }
        .onChange(of: text) { _, text in host.keep(text, for: key) }
    }

    private var shortened: some View {
        Section {
            Label { Text(.filesShortened(start.shownFiles, start.fileCount)) } icon: {
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Palette.warning)
            }
        }
        .surfaceRow()
    }

    private var verdicts: [CompanionVerdict] {
        summary?.filesLoading == true
            ? [.comment, .requestChanges] : [.comment, .approve, .requestChanges]
    }

    private var isShortened: Bool {
        verdict == .approve && start.shownFiles < start.fileCount
    }

    private var isReady: Bool {
        if let summary, pendingCount > 0,
            summary.writing?.draft?.locked == true || summary.isDraftOutdated || summary.isDraftUnshown
        {
            return false
        }
        return switch verdict {
        case .comment, .requestChanges: pendingCount > 0 ? ActionText.fits(text) : ActionText.isSendable(text)
        case .approve: schedule != .loading && ActionText.fits(text)
        }
    }

    private func readSchedule() async {
        schedule = .loading
        schedule = MergeSchedule(await host.refreshPull(reference, reports: false)?.autoMerge)
    }

    private func submit() {
        let write = CompanionWrite.submit(
            verdict: verdict, body: ActionText.trimmed(text),
            revision: pendingCount > 0 ? summary?.writing?.draft?.revision : nil,
            mergeShown: verdict == .approve && schedule.notice != nil)
        isTyping = false
        Task {
            if await host.write(
                write, on: reference, head: start.head, keeping: key, reason: verdict.reason)
            {
                dismiss()
            } else if verdict == .approve {
                await readSchedule()
            }
        }
    }
}

struct PendingSection: View {
    let host: HostModel
    let reference: ReviewReference
    let summary: CompanionReviewSummary
    var edit: ((WriteTarget) -> Void)?

    var body: some View {
        Section {
            if summary.writing?.draft?.locked == true {
                note(.draftLocked)
            } else if summary.isDraftOutdated {
                note(.draftOutdated)
            } else if summary.isDraftUnshown {
                note(.draftUnshown)
            }
            ForEach(summary.pending, id: \.id) { comment in
                PendingRow(
                    host: host, reference: reference, head: summary.head, comment: comment,
                    draft: summary.writing?.draft, edit: edit)
            }
        } header: {
            Text(.reviewPending)
        } footer: {
            if summary.pending.count < summary.pendingCount {
                Text(.listShortened(summary.pending.count, summary.pendingCount))
            }
        }
        .surfaceRow()
    }

    private func note(_ text: LocalizedStringResource) -> some View {
        Label { Text(text).font(.callout) } icon: {
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Palette.warning)
        }
    }
}

struct PendingRow: View {
    let host: HostModel
    let reference: ReviewReference
    let head: String
    let comment: CompanionDraftComment
    let draft: CompanionDraft?
    var edit: ((WriteTarget) -> Void)?

    var body: some View {
        HStack(alignment: .top, spacing: Spacing.medium) {
            VStack(alignment: .leading, spacing: Spacing.small) {
                Pill(text: .commentNotSent, tone: Palette.warning)
                if comment.outdated { Pill(text: .commentOutdated, tone: Palette.danger) }
                if comment.cut { Pill(text: .commentCut, tone: Palette.warning) }
                HostLine(comment.anchor.spot)
                    .font(.caption.monospaced())
                    .foregroundStyle(Palette.muted)
                Text(verbatim: HostText.passage(comment.body)).font(.callout)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            if let draft, !draft.locked {
                CommentMenu(
                    edit: comment.editable ? edit.map { open in { open(target) } } : nil,
                    delete: {
                        await host.write(
                            .removeDraft(comment: comment.id, revision: draft.revision), on: reference,
                            head: head)
                    }
                )
                .disabled(host.isActing || !host.isConnected)
            }
        }
        .padding(.vertical, Spacing.small)
    }

    private var target: WriteTarget {
        WriteTarget(
            reference, head: head, target: .draft(comment: comment.id), initial: comment.body,
            revision: draft?.revision ?? "")
    }
}

struct CommentMenu: View {
    var edit: (() -> Void)?
    var delete: (() async -> Bool)?
    @State private var asksDelete = false

    var body: some View {
        Menu {
            if let edit {
                Button(action: edit) {
                    Label { Text(.commentEdit) } icon: { Image(systemName: "pencil") }
                }
            }
            if delete != nil {
                Button(role: .destructive) { asksDelete = true } label: {
                    Label { Text(.commentDelete) } icon: { Image(systemName: "trash") }
                }
            }
        } label: {
            Image(systemName: "ellipsis")
                .frame(minWidth: Spacing.touch, minHeight: Spacing.touch)
                .contentShape(.rect)
        }
        .accessibilityLabel(Text(.commentMore))
        .confirmationDialog(
            Text(.commentDeleteQuestion), isPresented: $asksDelete, titleVisibility: .visible
        ) {
            Button(role: .destructive) {
                Task { _ = await delete?() }
            } label: {
                Text(.commentDelete)
            }
        }
    }
}

extension View {
    func sheetNotices(_ host: HostModel) -> some View {
        overlay(alignment: .top) {
            if let notice = host.notice {
                NoticeBar(notice: notice) { host.notice = nil }
            }
        }
        .animation(.snappy, value: host.notice)
    }
}
