import SwiftUI

struct PullRequestView: View {
    let host: HostModel
    let reference: ReviewReference
    @State private var shown: CompanionPullRequest?
    @State private var method: MergeMethod?
    @State private var asked: MergeAsked?
    @State private var asksMerge = false
    @State private var addsReviewer = false
    @State private var addsLabel = false
    @State private var label = ""
    @State private var hasRead = false

    private struct MergeAsked {
        let method: MergeMethod
        let pull: CompanionPullRequest

        var meaning: LocalizedStringResource {
            method.meaning(
                of: HostText.commit(pull.head), from: HostText.line(pull.sourceBranch),
                into: HostText.line(pull.targetBranch))
        }
    }

    var body: some View {
        List {
            if let shown {
                if !isCurrent { StaleSection(current: true) { self.shown = latest } }
                if shown.state == .open && shown.mayManage && !shown.autoMerge {
                    PullTextSection(pull: shown, reference: reference)
                }
                checks(shown)
                if shown.state == .open && shown.mayManage && !(shown.autoMerge && shown.draft) {
                    draft(shown)
                }
                reviewers(shown)
                labels(shown)
                merge(shown)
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
        .navigationTitle(Text(.pullChecks))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarVisibility(.hidden, for: .tabBar)
        .refreshable { await load() }
        .task(id: host.isConnected) { await load() }
        .onChange(of: latest) {
            if shown != nil, isCurrent { shown = latest }
        }
        .sheet(isPresented: $addsReviewer) {
            ReviewerSheet(host: host, repository: reference.repository) { login in
                send(.addReviewer(login: login))
            }
        }
        .alert(Text(.pullAddLabel), isPresented: $addsLabel) {
            TextField(text: $label) { Text(.pullLabelName) }
            Button { send(.addLabel(label: trimmedLabel)) } label: { Text(.pullAdd) }
                .disabled(trimmedLabel.isEmpty)
            Button(role: .cancel) {} label: { Text(.cancel) }
        }
        .alert(Text(.pullMergeQuestion), isPresented: $asksMerge, presenting: asked) { merge in
            Button {
                let change = CompanionChange.merge(
                    method: merge.method, targetBranch: merge.pull.targetBranch)
                Task { _ = await host.change(change, on: reference, head: merge.pull.head) }
            } label: {
                Text(merge.method.label)
            }
            Button(role: .cancel) {} label: { Text(.cancel) }
        } message: { merge in
            Text(verbatim: [merge.meaning, .pullMergeFaceID].map { String(localized: $0) }.joined(separator: " "))
        }
    }

    private var latest: CompanionPullRequest? { host.pulls[reference] }

    private var trimmedLabel: String { label.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var isCurrent: Bool {
        shown?.head == latest?.head && shown?.targetBranch == latest?.targetBranch
    }

    private var isIdle: Bool { host.isConnected && isCurrent && !host.isActing }

    private func load() async {
        await host.refreshPull(reference)
        if shown == nil || isCurrent { shown = latest }
        hasRead = true
    }

    private func send(_ change: CompanionChange) {
        guard let head = shown?.head else { return }
        label = ""
        Task { _ = await host.change(change, on: reference, head: head) }
    }

    private func checks(_ pull: CompanionPullRequest) -> some View {
        Section {
            if pull.checks.isEmpty {
                Text(.pullNoChecks).font(.callout).foregroundStyle(Palette.muted)
            }
            ForEach(Array(pull.checks.enumerated()), id: \.offset) { _, check in
                if check.log == nil {
                    CheckRow(check: check)
                } else {
                    NavigationLink(value: Destination.jobLog(repository: reference.repository, check: check)) {
                        CheckRow(check: check)
                    }
                }
            }
            if pull.canRerun && pull.mayManage {
                Button { send(.rerunFailed) } label: { Text(.pullRerun) }.disabled(!isIdle)
            }
        } header: {
            Text(.pullChecksSection)
        } footer: {
            if pull.checks.count < pull.checkCount {
                Text(.listShortened(pull.checks.count, Int(clamping: pull.checkCount)))
            }
        }
        .surfaceRow()
    }

    private func draft(_ pull: CompanionPullRequest) -> some View {
        Section {
            Button { send(.setDraft(draft: !pull.draft)) } label: {
                Text(pull.draft ? .pullMarkReady : .pullConvertDraft)
            }
            .disabled(!isIdle)
        } header: {
            if pull.draft { Text(.pullDraft) }
        }
        .surfaceRow()
    }

    private func reviewers(_ pull: CompanionPullRequest) -> some View {
        NameSection(
            title: .pullReviewers, empty: .pullNoReviewers, names: pull.reviewers, count: pull.reviewerCount,
            add: .pullAddReviewer, mayChange: pull.state == .open && pull.mayManage && !pull.autoMerge,
            isIdle: isIdle,
            onAdd: { addsReviewer = true }, onRemove: { send(.removeReviewer(login: $0)) })
    }

    private func labels(_ pull: CompanionPullRequest) -> some View {
        NameSection(
            title: .pullLabels, empty: .pullNoLabels, names: pull.labels, count: pull.labelCount,
            add: .pullAddLabel, mayChange: pull.state == .open && pull.mayManage && !pull.autoMerge,
            isIdle: isIdle,
            onAdd: { addsLabel = true }, onRemove: { send(.removeLabel(label: $0)) })
    }

    private func merge(_ pull: CompanionPullRequest) -> some View {
        Section {
            Fact(label: .factSource, value: HostText.line(pull.sourceBranch), isCode: true)
            Fact(label: .factTarget, value: HostText.line(pull.targetBranch), isCode: true)
            Fact(label: .factCommit, value: HostText.commit(pull.head), isCode: true)
            if pull.autoMerge {
                Text(.pullMergeScheduled).font(.callout).foregroundStyle(Palette.warning)
            }
            if let blocker = pull.mergeBlocker {
                Text(blocker.label).font(.callout).foregroundStyle(Palette.muted)
            } else if let chosen = chosen(in: pull), pull.mayMerge {
                Picker(selection: Binding(get: { chosen }, set: { method = $0 })) {
                    ForEach(pull.mergeMethods, id: \.self) { Text($0.label).tag($0) }
                } label: {
                    Text(.pullMergeMethod)
                }
                Text(MergeAsked(method: chosen, pull: pull).meaning)
                    .font(.footnote)
                    .foregroundStyle(Palette.muted)
                WideButton(title: .pullMerge, role: .primary, isBusy: host.isActing) {
                    asked = MergeAsked(method: chosen, pull: pull)
                    asksMerge = true
                }
                .disabled(!isIdle)
            }
        } header: {
            Text(.pullMergeSection)
        } footer: {
            if pull.state == .open, let missing = missingRight(pull) { Text(missing) }
        }
        .surfaceRow()
    }

    private func missingRight(_ pull: CompanionPullRequest) -> LocalizedStringResource? {
        switch (pull.mayManage, pull.mayMerge) {
        case (true, true): nil
        case (true, false): .pullNoMergeRight
        case (false, true): .pullNoManageRight
        case (false, false): .pullNoRight
        }
    }

    private func chosen(in pull: CompanionPullRequest) -> MergeMethod? {
        if let method, pull.mergeMethods.contains(method) { return method }
        return pull.mergeMethods.first
    }
}

private struct CheckRow: View {
    let check: CompanionCheck

    var body: some View {
        HStack(spacing: Spacing.medium) {
            VStack(alignment: .leading, spacing: Spacing.hairline) {
                HostLine(check.name).font(.callout)
                if let seconds = check.seconds {
                    Text(Duration.seconds(Int64(clamping: seconds)), format: .units(width: .narrow))
                        .font(.caption)
                        .foregroundStyle(Palette.muted)
                }
            }
            Spacer(minLength: 0)
            Pill(text: check.state.label, tone: check.state.tone)
        }
        .accessibilityElement(children: .combine)
    }
}

private struct NameSection: View {
    let title: LocalizedStringResource
    let empty: LocalizedStringResource
    let names: [String]
    let count: UInt64
    let add: LocalizedStringResource
    let mayChange: Bool
    let isIdle: Bool
    let onAdd: () -> Void
    let onRemove: (String) -> Void

    var body: some View {
        Section {
            if names.isEmpty {
                Text(empty).font(.callout).foregroundStyle(Palette.muted)
            }
            ForEach(names, id: \.self) { name in
                HStack {
                    HostLine(name)
                    Spacer(minLength: 0)
                    if mayChange {
                        Button(role: .destructive) { onRemove(name) } label: { Text(.pullRemove) }
                            .buttonStyle(.borderless)
                            .disabled(!isIdle)
                    }
                }
            }
            if mayChange {
                Button(action: onAdd) { Text(add) }.disabled(!isIdle)
            }
        } header: {
            Text(title)
        } footer: {
            if UInt64(names.count) < count { Text(.listShortened(names.count, Int(clamping: count))) }
        }
        .surfaceRow()
    }
}

private struct ReviewerSheet: View {
    let host: HostModel
    let repository: String
    let choose: (String) -> Void
    @State private var query = ""
    @State private var found: [ReviewerCandidate] = []
    @State private var foundNobody = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List(found, id: \.login) { candidate in
                Button {
                    choose(candidate.login)
                    dismiss()
                } label: {
                    VStack(alignment: .leading, spacing: Spacing.hairline) {
                        HostLine(candidate.login)
                        if let name = candidate.name {
                            HostLine(name).font(.caption).foregroundStyle(Palette.muted)
                        }
                    }
                }
                .surfaceRow()
            }
            .page()
            .overlay {
                if query.isEmpty {
                    EmptyNote(title: .pullFindReviewer, symbol: "person.badge.plus", detail: .pullFindReviewerDetail)
                } else if foundNobody {
                    EmptyNote(title: .pullNobodyFound, symbol: "person.slash", detail: .pullNobodyFoundDetail)
                }
            }
            .navigationTitle(Text(.pullAddReviewer))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Text(.cancel) }
                }
            }
            .searchable(text: $query)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .task(id: query) {
                let asked = query.trimmingCharacters(in: .whitespacesAndNewlines)
                foundNobody = false
                guard !asked.isEmpty else { return found = [] }
                do { try await Task.sleep(for: .milliseconds(300)) } catch { return }
                let answer = await host.reviewerCandidates(asked, in: repository)
                guard !Task.isCancelled else { return }
                if let answer {
                    found = answer
                    foundNobody = answer.isEmpty
                } else {
                    found = []
                }
            }
        }
        .sheetNotices(host)
    }
}

struct JobLogView: View {
    let host: HostModel
    let repository: String
    let check: CompanionCheck
    @State private var log: CompanionJobLog?
    @State private var hasRead = false

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                if let log {
                    if log.missingBefore { note(.logEarlier) }
                    ForEach(Array(log.lines.enumerated()), id: \.offset) { _, line in
                        Text(verbatim: line.isEmpty ? " " : line)
                            .font(.footnote.monospaced())
                            .typesettingLanguage(.code)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.vertical, 1)
                    }
                    if log.lines.isEmpty { note(.logEmpty) }
                    if log.missingAfter { note(.logLater) }
                }
            }
            .padding(Spacing.page)
        }
        .defaultScrollAnchor(.bottom, for: .initialOffset)
        .background(Palette.background)
        .overlay {
            if log == nil {
                if host.isConnected, !hasRead {
                    ProgressView()
                } else {
                    EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
                }
            }
        }
        .navigationTitle(Text(verbatim: HostText.line(check.name)))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarVisibility(.hidden, for: .tabBar)
        .task(id: host.isConnected) {
            guard host.isConnected, let job = check.log else { return }
            log = await host.jobLog(job, in: repository)
            hasRead = true
        }
    }

    private func note(_ text: LocalizedStringResource) -> some View {
        Text(text).font(.caption).foregroundStyle(Palette.warning)
    }
}
