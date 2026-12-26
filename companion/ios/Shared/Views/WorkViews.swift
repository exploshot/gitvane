import SwiftUI

struct ChangesView: View {
    let host: HostModel
    let repository: CompanionRepository
    @State private var asksStash = false
    @State private var stashMessage = ""
    @State private var history: FileHistoryReference?

    var body: some View {
        List {
            if let workspace {
                if let blocker = workspace.blocker { blockerSection(blocker) }
                if !workspace.files.isEmpty {
                    fileSection(workspace)
                    if workspace.mayChange { commitSection(workspace) }
                }
                if !workspace.mayChange {
                    Text(.changesNotAllowed).font(.footnote).foregroundStyle(Palette.muted).surfaceRow()
                }
            }
        }
        .page()
        .overlay {
            if workspace == nil {
                if host.isConnected {
                    ProgressView()
                } else {
                    EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
                }
            } else if workspace?.files.isEmpty == true {
                EmptyNote(title: .changesEmpty, symbol: "checkmark.circle", detail: .changesEmptyDetail)
            }
        }
        .navigationDestination(item: $history) { file in
            FileHistoryView(host: host, reference: file)
        }
        .navigationTitle(Text(.changesTitle))
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await host.refreshWorkspace(repository.id) }
        .task(id: host.isConnected) { await host.refreshWorkspace(repository.id) }
        .alert(Text(.stashChangesTitle), isPresented: $asksStash) {
            TextField(String(localized: .stashMessagePrompt), text: $stashMessage)
            Button { stash(untracked: false) } label: { Text(.stashChanges) }
            Button { stash(untracked: true) } label: { Text(.stashWithNew) }
            Button(role: .cancel) {} label: { Text(.cancel) }
        }
    }

    private var workspace: CompanionWorkspace? { host.workspaces[repository.id] }

    private var isIdle: Bool { host.isConnected && !host.isActing }

    private func act(_ work: CompanionRepositoryWork) {
        Task { _ = await host.work(work, in: repository.id) }
    }

    private func stash(untracked: Bool) {
        guard let seen = workspace?.filesSeen else { return }
        let message = stashMessage.isEmpty ? nil : stashMessage
        Task {
            if await host.work(.stash(message: message, untracked: untracked, seen: seen), in: repository.id) {
                stashMessage = ""
            }
        }
    }

    private func blockerSection(_ blocker: CompanionWorkBlocker) -> some View {
        Section {
            Label {
                switch blocker {
                case .operationInProgress: Text(.refusedOperationInProgress)
                case .detachedHead: Text(.refusedDetachedHead)
                }
            } icon: {
                Image(systemName: "exclamationmark.triangle").foregroundStyle(Palette.warning)
            }
            .font(.callout)
        }
        .surfaceRow()
    }

    private func fileSection(_ workspace: CompanionWorkspace) -> some View {
        Section {
            ForEach(workspace.files, id: \.key) { file in
                fileRow(file, in: workspace)
            }
            if workspace.mayChange {
                Button { act(.stage(file: nil, seen: workspace.filesSeen)) } label: { Text(.stageAll) }
                    .disabled(!isIdle || !workspace.files.contains { $0.unstaged })
                Button { act(.unstage(file: nil, seen: workspace.filesSeen)) } label: { Text(.unstageAll) }
                    .disabled(!isIdle || workspace.staged.isEmpty)
                Button { asksStash = true } label: { Text(.stashChangesTitle) }
                    .disabled(!isIdle)
            }
            if workspace.mayRewrite && workspace.files.contains(where: discards) {
                Button(role: .destructive) { host.ask(.discard(file: nil), in: repository.id) } label: {
                    Text(.discardAll)
                }
                .disabled(!isIdle)
            }
        } footer: {
            if UInt64(workspace.files.count) < workspace.count {
                Text(.listShortened(workspace.files.count, Int(clamping: workspace.count)))
            }
        }
        .surfaceRow()
    }

    private func fileRow(_ file: CompanionWorkFile, in workspace: CompanionWorkspace) -> some View {
        let mayAct = workspace.mayChange && !file.conflicted
        let stage = CompanionRepositoryWork.stage(file: file.key, seen: workspace.filesSeen)
        let unstage = CompanionRepositoryWork.unstage(file: file.key, seen: workspace.filesSeen)
        let isPartly = file.staged && file.unstaged
        let mark = file.staged ? (isPartly ? "circle.lefthalf.filled" : "checkmark.circle.fill") : "circle"
        return Button {
            if !isPartly { act(file.unstaged ? stage : unstage) }
        } label: {
            HStack(spacing: Spacing.medium) {
                Image(systemName: mark)
                    .foregroundStyle(file.staged ? Palette.success : Palette.muted)
                Text(verbatim: HostText.line(file.path))
                    .font(.callout.monospaced())
                    .foregroundStyle(Palette.text)
                    .lineLimit(2)
                    .truncationMode(.middle)
                Spacer(minLength: 0)
                state(file)
            }
        }
        .disabled(!mayAct || !isIdle)
        .accessibilityHint(Text(file.unstaged ? .stage : .unstage))
        .contextMenu {
            if !file.untracked {
                Button {
                    history = FileHistoryReference(
                        repository: repository.id, revision: nil, file: file.key, path: file.path)
                } label: {
                    Text(.fileHistoryTitle)
                }
            }
            if workspace.mayRewrite && discards(file) { discardButton(file.key) }
        }
        .swipeActions {
            if workspace.mayRewrite && discards(file) { discardButton(file.key) }
            if mayAct && file.unstaged {
                Button { act(stage) } label: { Text(.stage) }.tint(Palette.success).disabled(!isIdle)
            }
            if mayAct && file.staged {
                Button { act(unstage) } label: { Text(.unstage) }.disabled(!isIdle)
            }
        }
    }

    private func discards(_ file: CompanionWorkFile) -> Bool {
        file.unstaged && !file.untracked && !file.conflicted
    }

    private func discardButton(_ file: String) -> some View {
        Button { host.ask(.discard(file: file), in: repository.id) } label: { Text(.discard) }
            .tint(Palette.danger)
            .disabled(!isIdle)
    }

    @ViewBuilder
    private func state(_ file: CompanionWorkFile) -> some View {
        if file.conflicted {
            Pill(text: .changeConflicted, tone: Palette.danger)
        } else if file.untracked {
            Pill(text: .changeNew, tone: Palette.accent)
        } else if file.staged && file.unstaged {
            Pill(text: .changePartly, tone: Palette.warning)
        }
    }

    private func commitSection(_ workspace: CompanionWorkspace) -> some View {
        let key = UnsentKey(commitIn: repository.id)
        let message = Binding(
            get: { host.unsent[key]?.text ?? "" },
            set: { host.keep($0, for: key) })
        let isEmpty = message.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return Section {
            TextField(String(localized: .commitMessagePrompt), text: message, axis: .vertical)
                .lineLimit(3...8)
                .disabled(host.isActing)
            if let branch = workspace.branch {
                WideButton(title: .commitTo(HostText.line(branch)), role: .primary, isBusy: host.isActing) {
                    act(.commit(message: message.wrappedValue, seen: workspace.stagedSeen))
                }
                .disabled(!isIdle || isEmpty || workspace.staged.isEmpty || workspace.blocker != nil)
            }
        } header: {
            Text(.commitTitle)
        }
        .surfaceRow()
    }
}

struct SyncBar: View {
    let host: HostModel
    let repository: String

    var body: some View {
        if let workspace = host.workspaces[repository], workspace.maySync {
            ActionBar {
                if workspace.mayOverwrite && host.rejectedPush == repository {
                    WideButton(title: .leasePush, role: .dangerous) {
                        host.ask(.leasePush, in: repository)
                    }
                    .disabled(!host.isConnected || host.isActing || workspace.blocker != nil)
                }
                HStack(spacing: Spacing.small) {
                    button(.syncFetch, .fetch, in: workspace)
                    button(pullTitle(workspace), .pull, in: workspace)
                }
                button(
                    pushTitle(workspace),
                    .push(publish: workspace.upstream == nil, seen: workspace.pushTarget?.seen ?? ""),
                    in: workspace)
            }
        }
    }

    private func button(
        _ title: LocalizedStringResource, _ work: CompanionRepositoryWork, in workspace: CompanionWorkspace
    ) -> some View {
        WideButton(title: title, role: .secondary) {
            Task { _ = await host.work(work, in: repository) }
        }
        .disabled(!host.isConnected || host.isActing || workspace.blocker != nil || !workspace.allows(work))
    }

    private func pullTitle(_ workspace: CompanionWorkspace) -> LocalizedStringResource {
        guard let behind = workspace.behind, behind > 0 else { return .syncPull }
        return .syncPullCount(Int(behind))
    }

    private func pushTitle(_ workspace: CompanionWorkspace) -> LocalizedStringResource {
        guard let target = workspace.pushTarget else { return .syncPush }
        let destination = HostText.line("\(target.remote)/\(target.branch)")
        if workspace.upstream == nil { return .syncPublishTo(destination) }
        guard let ahead = workspace.ahead, ahead > 0 else { return .syncPushTo(destination) }
        return .syncPushCountTo(Int(ahead), destination)
    }
}

struct SwitchAction: ViewModifier {
    let host: HostModel
    let repository: String
    let branch: CompanionBranch

    func body(content: Content) -> some View {
        if let workspace = host.workspaces[repository], workspace.mayChange || workspace.mayRewrite,
            !branch.remote && !branch.current
        {
            content
                .swipeActions {
                    if workspace.mayRewrite && branch.worktree == nil { deleteButton }
                    if workspace.mayChange { button }
                }
                .contextMenu {
                    if workspace.mayChange { button }
                    if workspace.mayRewrite && branch.worktree == nil { deleteButton }
                }
        } else {
            content
        }
    }

    private var deleteButton: some View {
        DeleteButton(
            host: host, repository: repository,
            rewrite: .deleteBranch(reference: branch.reference))
    }

    private var button: some View {
        Button {
            Task { _ = await host.work(.switchBranch(target: branch.reference, choice: nil), in: repository) }
        } label: {
            Label { Text(.switchToBranch) } icon: { Image(systemName: "arrow.triangle.swap") }
        }
        .tint(Palette.accent)
        .disabled(!host.isConnected || host.isActing)
    }
}

struct SwitchBlockedDialog: ViewModifier {
    let host: HostModel
    let repository: String

    func body(content: Content) -> some View {
        let blocked = host.blockedSwitch.flatMap { $0.repository == repository ? $0 : nil }
        let shown = Binding(
            get: { blocked != nil },
            set: { if !$0 { host.blockedSwitch = nil } })
        content.confirmationDialog(
            Text(.switchBlockedTitle), isPresented: shown, titleVisibility: .visible, presenting: blocked
        ) { blocked in
            if blocked.canCarry {
                choice(.switchTakeAlong, .takeAlong, for: blocked)
            }
            choice(.switchStash, .stash, for: blocked)
        } message: { blocked in
            Text(blocked.canCarry ? .switchBlockedCarryMeaning : .switchBlockedStashMeaning)
        }
    }

    private func choice(
        _ title: LocalizedStringResource, _ choice: CompanionSwitchChoice, for blocked: BlockedSwitch
    ) -> some View {
        Button {
            Task {
                _ = await host.work(.switchBranch(target: blocked.target, choice: choice), in: repository)
            }
        } label: {
            Text(title)
        }
    }
}

struct StashActions: ViewModifier {
    let host: HostModel
    let repository: String
    let stash: String
    let done: @MainActor () async -> Void

    func body(content: Content) -> some View {
        if let workspace = host.workspaces[repository], workspace.mayChange || workspace.mayRewrite {
            content
                .swipeActions {
                    if workspace.mayRewrite { deleteButton }
                    if workspace.mayChange { buttons }
                }
                .contextMenu {
                    if workspace.mayChange { buttons }
                    if workspace.mayRewrite { deleteButton }
                }
        } else {
            content
        }
    }

    private var deleteButton: some View {
        DeleteButton(host: host, repository: repository, rewrite: .deleteStash(stash: stash))
    }

    @ViewBuilder
    private var buttons: some View {
        button(.stashApply, .applyStash(stash: stash))
        button(.stashPop, .popStash(stash: stash))
    }

    private func button(_ title: LocalizedStringResource, _ work: CompanionRepositoryWork) -> some View {
        Button {
            Task {
                if await host.work(work, in: repository) { await done() }
            }
        } label: {
            Text(title)
        }
        .disabled(!host.isConnected || host.isActing)
    }
}
