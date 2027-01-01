import SwiftUI

struct HistoryView: View {
    let host: HostModel
    let repository: CompanionRepository
    let reference: String?
    @State private var reading = Reading<CompanionHistory>()

    var body: some View {
        ReadingList(host: host, reading: reading) { history in
            Section {
                ForEach(history.commits, id: \.id) { commit in
                    CommitLink(repository: repository.id, commit: commit, stash: false)
                }
                if let next = history.next {
                    if let problem = reading.problem {
                        Text(verbatim: problem).font(.footnote).foregroundStyle(Palette.warning)
                    }
                    Button { Task { await more(after: next) } } label: { Text(.historyShowMore) }
                        .disabled(!host.isConnected || reading.isLoading)
                }
            } footer: {
                if history.cut { Text(.historyCut) }
            }
            .surfaceRow()
        } read: {
            try await host.connection.history(repository: repository.id, reference: reference, after: nil)
        }
        .overlay {
            if let history = reading.value, history.commits.isEmpty, !history.cut {
                EmptyNote(title: .historyEmpty, symbol: "clock", detail: .historyEmptyDetail)
            }
        }
        .navigationTitle(title)
    }

    private var title: Text {
        if let branch = reading.value?.branch {
            Text(verbatim: HostText.line(branch))
        } else {
            Text(.historyTitle)
        }
    }

    private func more(after next: CompanionHistoryCursor) async {
        await reading.extend { held in
            guard held.next == next else { return held }
            var page = try await host.connection.history(
                repository: repository.id, reference: reference, after: next)
            page.commits = held.commits + page.commits
            return page
        }
    }
}

struct FileHistoryView: View {
    let host: HostModel
    let reference: FileHistoryReference
    @State private var reading = Reading<CompanionHistory>()
    @State private var isOldComputer = false

    var body: some View {
        ReadingList(host: host, reading: reading) { history in
            Section {
                ForEach(history.commits, id: \.id) { commit in
                    CommitLink(repository: reference.repository, commit: commit, stash: false)
                }
            } header: {
                Text(verbatim: HostText.revealed(reference.path)).textCase(nil)
            } footer: {
                if history.cut { Text(.fileHistoryCut) }
            }
            .surfaceRow()
        } read: {
            do {
                return try await host.connection.fileHistory(
                    repository: reference.repository, revision: reference.revision,
                    file: reference.file)
            } catch CompanionError.Refused(code: Refusal.malformedRequest) {
                isOldComputer = true
                throw CancellationError()
            }
        }
        .overlay {
            if isOldComputer {
                EmptyNote(title: .fileHistoryTitle, symbol: "arrow.up.circle", detail: .fileHistoryUpdate)
            } else if let history = reading.value, history.commits.isEmpty {
                EmptyNote(title: .historyEmpty, symbol: "clock", detail: .fileHistoryEmptyDetail)
            }
        }
        .navigationTitle(Text(.fileHistoryTitle))
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct CommitView: View {
    let host: HostModel
    let reference: CommitReference
    @State private var reading = Reading<CompanionChanges>()

    var body: some View {
        ReadingList(host: host, reading: reading) { changes in
            Section {
                Text(verbatim: HostText.passage(changes.message)).font(.callout)
                Fact(label: .factCommit, value: HostText.commit(changes.commit.id), isCode: true)
                if !changes.commit.author.isEmpty {
                    Fact(label: .factAuthor, value: HostText.line(changes.commit.author))
                }
                if let date = changes.commit.atSeconds.map({ Date(timeIntervalSince1970: Double($0)) }) {
                    Fact(label: .factDate, value: date.formatted(date: .abbreviated, time: .shortened))
                }
            }
            .surfaceRow()
            Section {
                ForEach(Array(changes.files.enumerated()), id: \.offset) { index, file in
                    let diff = ReviewFileReference(commit: reference, files: changes.files, index: index)
                    NavigationLink(value: Destination.file(diff)) { ChangedFileRow(file: file) }
                }
            } header: {
                Text(.changedFiles)
            } footer: {
                if changes.files.count < changes.fileCount {
                    Text(.listShortened(changes.files.count, Int(clamping: changes.fileCount)))
                }
            }
            .surfaceRow()
        } read: {
            try await host.connection.changes(
                repository: reference.repository, commit: reference.commit, stash: reference.stash)
        }
        .navigationTitle(Text(reference.stash ? .stashTitle : .commitTitle))
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct BranchesView: View {
    let host: HostModel
    let repository: CompanionRepository
    @State private var reading = Reading<CompanionRefs>()
    @State private var search = ""

    private var asked: String { ActionText.trimmed(search) }

    private func matches(_ name: String) -> Bool {
        asked.isEmpty || name.localizedStandardContains(asked)
    }

    var body: some View {
        ReadingList(host: host, reading: reading) { refs in
            let listed = refs.branches.filter { matches($0.name) }
            let tagged = refs.tags.filter(matches)
            if listed.isEmpty, tagged.isEmpty, !asked.isEmpty {
                Section { Text(.searchEmpty).font(.callout).foregroundStyle(Palette.muted) }
                    .surfaceRow()
            }
            branches(.branchesLocal, listed.filter { !$0.remote })
            branches(.branchesRemote, listed.filter(\.remote))
            if UInt64(refs.branches.count) < refs.branchCount {
                Section {
                } footer: {
                    Text(.listShortened(refs.branches.count, Int(clamping: refs.branchCount)))
                }
            }
            if !tagged.isEmpty { tags(refs, listed: tagged) }
        } read: {
            try await host.connection.refs(repository: repository.id)
        }
        .searchable(text: $search, prompt: Text(.branchesSearch))
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .navigationTitle(Text(.branchesTitle))
        .navigationBarTitleDisplayMode(.inline)
        .modifier(SwitchBlockedDialog(host: host, repository: repository.id))
        .onChange(of: host.rewrites) {
            Task { await reading.load { try await host.connection.refs(repository: repository.id) } }
        }
        .task(id: host.isConnected) { await host.refreshWorkspace(repository.id) }
        .onChange(of: host.workspaces[repository.id]?.branch) { old, _ in
            guard old != nil else { return }
            Task { await reading.load { try await host.connection.refs(repository: repository.id) } }
        }
    }

    @ViewBuilder
    private func branches(_ title: LocalizedStringResource, _ listed: [CompanionBranch]) -> some View {
        if !listed.isEmpty {
            Section {
                ForEach(listed, id: \.reference) { branch in
                    NavigationLink(value: Destination.history(repository, reference: branch.reference)) {
                        BranchRow(branch: branch)
                    }
                    .modifier(SwitchAction(host: host, repository: repository.id, branch: branch))
                }
            } header: {
                Text(title)
            }
            .surfaceRow()
        }
    }

    private func tags(_ refs: CompanionRefs, listed: [String]) -> some View {
        Section {
            ForEach(listed, id: \.self) { tag in
                NavigationLink(value: Destination.history(repository, reference: "refs/tags/\(tag)")) {
                    Text(verbatim: HostText.revealed(tag)).font(.callout.monospaced())
                }
                .modifier(
                    DeleteAction(host: host, repository: repository.id, rewrite: .deleteTag(name: tag)))
            }
        } header: {
            Text(.tagsTitle)
        } footer: {
            if refs.tagsMore {
                Text(.listCut(refs.tags.count))
            } else if UInt64(refs.tags.count) < refs.tagCount {
                Text(.listShortened(refs.tags.count, Int(clamping: refs.tagCount)))
            }
        }
        .surfaceRow()
    }
}

struct StashesView: View {
    let host: HostModel
    let repository: CompanionRepository
    @State private var reading = Reading<CompanionStashes>()

    var body: some View {
        ReadingList(host: host, reading: reading) { listed in
            Section {
                ForEach(listed.stashes, id: \.id) { stash in
                    CommitLink(repository: repository.id, commit: stash, stash: true)
                        .modifier(StashActions(host: host, repository: repository.id, stash: stash.id) {
                            await reading.load { try await host.connection.stashes(repository: repository.id) }
                        })
                }
            } footer: {
                if UInt64(listed.stashes.count) < listed.count {
                    Text(.listShortened(listed.stashes.count, Int(clamping: listed.count)))
                }
            }
            .surfaceRow()
        } read: {
            try await host.connection.stashes(repository: repository.id)
        }
        .overlay {
            if reading.value?.stashes.isEmpty == true {
                EmptyNote(title: .stashesEmpty, symbol: "tray", detail: .stashesEmptyDetail)
            }
        }
        .onChange(of: host.rewrites) {
            Task { await reading.load { try await host.connection.stashes(repository: repository.id) } }
        }
        .navigationTitle(Text(.stashesTitle))
        .navigationBarTitleDisplayMode(.inline)
        .task(id: host.isConnected) { await host.refreshWorkspace(repository.id) }
    }
}

private struct ReadingList<Value: Sendable, Content: View>: View {
    let host: HostModel
    let reading: Reading<Value>
    @ViewBuilder let content: (Value) -> Content
    let read: @MainActor () async throws -> Value

    var body: some View {
        List {
            if let value = reading.value {
                if let problem = reading.problem {
                    Section {
                        Text(verbatim: problem).font(.footnote).foregroundStyle(Palette.warning)
                    }
                    .surfaceRow()
                }
                content(value)
            }
        }
        .page()
        .overlay {
            if reading.value == nil {
                if let problem = reading.problem {
                    ContentUnavailableView {
                        Label { Text(verbatim: problem) } icon: {
                            Image(systemName: "exclamationmark.triangle")
                        }
                    }
                } else if host.isConnected {
                    if reading.isLoading { ProgressView() }
                } else {
                    EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
                }
            }
        }
        .refreshable { await load() }
        .task(id: host.isConnected) {
            if reading.value == nil { await load() }
        }
    }

    private func load() async {
        guard host.isConnected else { return }
        await reading.load(read)
    }
}

private struct CommitLink: View {
    let repository: String
    let commit: CompanionCommit
    let stash: Bool

    var body: some View {
        let reference = CommitReference(repository: repository, commit: commit.id, stash: stash)
        NavigationLink(value: Destination.commit(reference)) {
            VStack(alignment: .leading, spacing: Spacing.hairline) {
                EntryRow(
                    context: context,
                    date: commit.atSeconds.map { Date(timeIntervalSince1970: Double($0)) },
                    title: HostText.line(commit.subject),
                    detail: commit.names.isEmpty
                        ? nil : commit.names.map { HostText.revealed($0) }.joined(separator: ", ")
                ) {
                    EmptyView()
                }
                if UInt64(commit.names.count) < commit.nameCount {
                    Text(.listShortened(commit.names.count, Int(clamping: commit.nameCount)))
                        .font(.caption).foregroundStyle(Palette.muted)
                }
            }
        }
    }

    private var context: String {
        let id = HostText.commit(commit.id)
        return commit.author.isEmpty ? id : "\(id) · \(HostText.line(commit.author))"
    }
}

private struct ChangedFileRow: View {
    let file: CompanionReviewFile

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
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

private struct BranchRow: View {
    let branch: CompanionBranch

    private var divergence: LocalizedStringResource {
        if let ahead = branch.ahead, let behind = branch.behind {
            ahead == 0 && behind == 0 ? .branchUpToDate : .aheadBehind(Int(ahead), Int(behind))
        } else {
            .branchNotCounted
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
            Text(verbatim: HostText.revealed(branch.name)).font(.callout.monospaced())
            if let worktree = branch.worktree {
                Text(.branchWorktree(HostText.line(worktree))).font(.caption).foregroundStyle(Palette.muted)
            }
            if branch.upstream != nil {
                Text(divergence)
                    .font(.caption)
                    .foregroundStyle(Palette.muted)
            }
            if branch.current { Pill(text: .branchCheckedOut, tone: Palette.accent) }
        }
        .accessibilityElement(children: .combine)
    }
}
