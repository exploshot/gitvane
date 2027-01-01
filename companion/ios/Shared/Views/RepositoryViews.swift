import SwiftUI

struct RepositoriesView: View {
    let host: HostModel

    var body: some View {
        List(host.snapshot.repositories, id: \.id) { repository in
            NavigationLink(value: Destination.repository(repository)) {
                RepositoryRow(repository: repository, status: host.snapshot.statuses[repository.id])
            }
            .surfaceRow()
        }
        .page()
        .overlay {
            if host.snapshot.repositories.isEmpty {
                if host.snapshot.takenAt != nil {
                    EmptyNote(title: .repositoriesEmpty, symbol: "folder", detail: .repositoriesEmptyDetail)
                } else if host.isConnected {
                    ProgressView()
                } else {
                    EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
                }
            }
        }
        .navigationTitle(Text(.tabRepositories))
        .refreshable { await load() }
        .task(id: host.isConnected) { await load() }
    }

    private func load() async {
        await host.refresh()
        await host.refreshStatuses()
    }
}

private struct RepositoryRow: View {
    let repository: CompanionRepository
    let status: CompanionStatus?

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
            HostLine(repository.name).font(.body.weight(.medium)).lineLimit(2)
            if let status {
                BranchName(status: status).lineLimit(1).truncationMode(.middle)
                ChangeCount(status: status)
            }
        }
        .padding(.vertical, Spacing.small)
        .accessibilityElement(children: .combine)
    }
}

private struct BranchName: View {
    let status: CompanionStatus

    var body: some View {
        Group {
            if let branch = status.branch {
                HostLine(branch).font(.caption.monospaced())
            } else {
                Text(.detachedHead).font(.caption)
            }
        }
        .foregroundStyle(Palette.muted)
    }
}

private struct ChangeCount: View {
    let status: CompanionStatus

    var body: some View {
        if status.conflicted > 0 {
            Pill(text: .conflictCount(Int(clamping: status.conflicted)), tone: Palette.danger)
        } else if status.changed > 0 {
            Pill(text: .changeCount(Int(clamping: status.changed)), tone: Palette.warning)
        } else {
            Pill(text: .clean, tone: Palette.success)
        }
    }
}

struct RepositoryView: View {
    let host: HostModel
    let repository: CompanionRepository

    private static let runsShown = 20

    var body: some View {
        List {
            changesSection
            if let status = host.snapshot.statuses[repository.id] { statusSection(status) }
            if let worktrees = host.worktrees[repository.id] { worktreeSection(worktrees) }
            historySection
            pullRequestSection
            issuesSection
            runSection
        }
        .page()
        .navigationTitle(Text(verbatim: HostText.line(repository.name)))
        .safeAreaInset(edge: .bottom) { SyncBar(host: host, repository: repository.id) }
        .toolbar {
            if host.workspaces[repository.id]?.mayRewrite == true { rewriteMenu }
        }
        .refreshable { await load() }
        .task(id: host.isConnected) { await load() }
    }

    private func load() async {
        await host.refreshRepository(repository.id)
        await host.refreshWorkspace(repository.id)
        await host.refreshExecutions(repository.id)
    }

    private var flowRows: some View {
        ForEach(host.executions[repository.id] ?? [], id: \.execution) { flow in
            HStack(spacing: Spacing.medium) {
                VStack(alignment: .leading, spacing: Spacing.hairline) {
                    HostLine(flow.title).font(.callout.weight(.medium))
                    HostLine(flow.flow).font(.caption).foregroundStyle(Palette.muted)
                }
                Spacer()
                if flow.interrupted {
                    control(.resumeFlow(execution: flow.execution, revision: flow.revision), .agentResume)
                }
                control(.stopFlow(execution: flow.execution, revision: flow.revision), .agentStop)
            }
        }
    }

    private func control(_ work: CompanionAgentWork, _ title: LocalizedStringResource) -> some View {
        Button { Task { _ = await host.controlAgent(work, in: repository.id) } } label: {
            Text(title).frame(minHeight: Spacing.touch)
        }
        .buttonStyle(.borderless)
        .disabled(!host.isConnected || host.isActing)
    }

    private var rewriteMenu: some View {
        Menu {
            Button { host.ask(nil, in: repository.id) } label: { Text(.rebaseOnto) }
            Button { host.ask(.restack, in: repository.id) } label: { Text(.restack) }
        } label: {
            Label { Text(.repositoryMenu) } icon: { Image(systemName: "ellipsis.circle") }
        }
        .disabled(!host.isConnected || host.isActing)
    }

    private var changesSection: some View {
        Section {
            NavigationLink(value: Destination.changes(repository)) {
                Label { Text(.changesTitle) } icon: { Image(systemName: "square.and.pencil") }
            }
        }
        .surfaceRow()
    }

    private var historySection: some View {
        Section {
            NavigationLink(value: Destination.history(repository, reference: nil)) {
                Label { Text(.historyTitle) } icon: { Image(systemName: "clock.arrow.circlepath") }
            }
            NavigationLink(value: Destination.branches(repository)) {
                Label { Text(.branchesTitle) } icon: { Image(systemName: "arrow.triangle.branch") }
            }
            NavigationLink(value: Destination.stashes(repository)) {
                Label { Text(.stashesTitle) } icon: { Image(systemName: "tray.full") }
            }
        }
        .surfaceRow()
    }

    private var pullRequestSection: some View {
        Section {
            NavigationLink(value: Destination.newPullRequest(repository)) {
                Label { Text(.pullNew) } icon: { Image(systemName: "arrow.triangle.pull") }
            }
        }
        .surfaceRow()
    }

    private var issuesSection: some View {
        Section {
            NavigationLink(value: Destination.issues(repository)) {
                Label { Text(.issuesTitle) } icon: { Image(systemName: "smallcircle.filled.circle") }
            }
        }
        .surfaceRow()
    }

    private func statusSection(_ status: CompanionStatus) -> some View {
        Section {
            Fact(
                label: .factBranch,
                value: status.branch.map { HostText.line($0) } ?? String(localized: .detachedHead),
                isCode: status.branch != nil)
            if let head = status.head {
                Fact(label: .factCommit, value: HostText.commit(head), isCode: true)
            }
            if let ahead = status.ahead, let behind = status.behind {
                Fact(label: .factUpstream, value: String(localized: .aheadBehind(Int(ahead), Int(behind))))
            } else {
                Fact(label: .factUpstream, value: String(localized: .noUpstream))
            }
            if status.conflicted > 0 {
                Fact(label: .factConflicts, value: status.conflicted.formatted())
            }
            Fact(label: .factStaged, value: status.staged.formatted())
            Fact(label: .factUnstaged, value: status.unstaged.formatted())
            if !status.files.isEmpty {
                NavigationLink {
                    ChangedFilesView(status: status)
                } label: {
                    Text(.changedFiles)
                }
            }
        } header: {
            Text(.statusTitle)
        }
        .surfaceRow()
    }

    private func worktreeSection(_ listed: CompanionWorktreeList) -> some View {
        Section {
            ForEach(Array(listed.worktrees.enumerated()), id: \.offset) { _, worktree in
                HStack(spacing: Spacing.medium) {
                    VStack(alignment: .leading, spacing: Spacing.hairline) {
                        HostLine(worktree.name).font(.callout.weight(.medium))
                        if let branch = worktree.branch {
                            HostLine(branch).font(.caption.monospaced()).foregroundStyle(Palette.muted)
                        } else {
                            Text(.detachedHead).font(.caption).foregroundStyle(Palette.muted)
                        }
                    }
                    Spacer()
                    if worktree.locked {
                        Image(systemName: "lock.fill")
                            .foregroundStyle(Palette.muted)
                            .accessibilityLabel(Text(.worktreeLocked))
                    }
                    if worktree.current { Pill(text: .worktreeCurrent, tone: Palette.accent) }
                }
                .accessibilityElement(children: .combine)
                .modifier(
                    DeleteAction(
                        host: host, repository: repository.id,
                        rewrite: .deleteWorktree(worktree: worktree.key),
                        offered: !worktree.current && !worktree.locked))
            }
        } header: {
            Text(.worktreesTitle)
        } footer: {
            if UInt64(listed.worktrees.count) < listed.count {
                Text(.listShortened(listed.worktrees.count, Int(clamping: listed.count)))
            }
        }
        .surfaceRow()
    }

    private var runSection: some View {
        let runs = host.snapshot.runs[repository.id] ?? []
        let hidden = host.snapshot.unknownRuns?[repository.id] ?? 0
        return Section {
            if host.mayStartAgents {
                Button { host.starting = AgentStartRequest(repository: repository) } label: {
                    Label { Text(.agentStartAnAgent) } icon: { Image(systemName: "play.circle") }
                }
                .disabled(!host.isConnected || host.isActing)
                flowRows
                if let flows = host.executions[repository.id],
                    let count = host.executionCounts[repository.id], UInt64(flows.count) < count {
                    Text(.listShortened(flows.count, Int(clamping: count)))
                        .font(.caption).foregroundStyle(Palette.muted)
                }
            }
            if hidden > 0 {
                Text(.runsUnknown(Int(hidden))).font(.callout).foregroundStyle(Palette.muted)
            } else if runs.isEmpty {
                Text(.runsEmpty).font(.callout).foregroundStyle(Palette.muted)
            }
            ForEach(runs.prefix(Self.runsShown), id: \.id) { run in
                NavigationLink(value: Destination.run(RunReference(repository: repository.id, run: run))) {
                    RunRow(run: run)
                }
            }
        } header: {
            Text(.agentsTitle)
        } footer: {
            if runs.count > Self.runsShown { Text(.runsShown(Self.runsShown)) }
        }
        .surfaceRow()
    }
}

private struct ChangedFilesView: View {
    let status: CompanionStatus

    var body: some View {
        List {
            Section {
                ForEach(status.files, id: \.path) { file in
                    VStack(alignment: .leading, spacing: Spacing.small) {
                        HostLine(file.path).font(.footnote.monospaced())
                        HStack(spacing: Spacing.medium) {
                            if file.conflicted { Pill(text: .fileConflicted, tone: Palette.danger) }
                            if file.staged { Pill(text: .fileStaged, tone: Palette.success) }
                            if file.unstaged { Pill(text: .fileUnstaged, tone: Palette.warning) }
                        }
                    }
                    .accessibilityElement(children: .combine)
                }
                .surfaceRow()
            } footer: {
                if status.files.count < status.changed {
                    Text(.listShortened(status.files.count, Int(clamping: status.changed)))
                }
            }
        }
        .page()
        .navigationTitle(Text(.changedFiles))
        .navigationBarTitleDisplayMode(.inline)
    }
}
