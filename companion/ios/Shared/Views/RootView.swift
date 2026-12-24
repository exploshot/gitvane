import SwiftUI

struct RootView: View {
    @Bindable var app: AppModel
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            if app.isUnread {
                UnreadView(app: app)
            } else if app.computers.isEmpty {
                WelcomeView(app: app)
            } else {
                tabs
            }
        }
        .tint(Palette.accent)
        .sheet(item: $app.pairing) { pairing in
            PairingView(pairing: pairing)
        }
        .sheet(
            item: Binding(get: { app.host?.rewriting }, set: { app.host?.rewriting = $0 })
        ) { request in
            if let host = app.host { RewriteSheet(host: host, request: request) }
        }
        .sheet(
            item: Binding(get: { app.host?.starting }, set: { app.host?.starting = $0 })
        ) { request in
            if let host = app.host {
                AgentStartSheet(host: host, request: request) {
                    app.paths[app.tab, default: []].append(.run($0))
                }
            }
        }
        .alert(
            Text(.problemTitle),
            isPresented: Binding(get: { app.problem != nil }, set: { if !$0 { app.clearProblem() } })
        ) {
            Button { app.clearProblem() } label: { Text(.close) }
        } message: {
            Text(verbatim: app.problem ?? "")
        }
        .modifier(LockCover(asksOwner: app.host?.isAskingOwner == true))
        .environment(app.lock)
        .onChange(of: scenePhase, initial: true) { _, phase in
            switch phase {
            case .background: app.enterBackground()
            case .active: app.enterForeground()
            default: break
            }
        }
    }

    private var tabs: some View {
        TabView(selection: $app.tab) {
            Tab(value: AppTab.overview) {
                stack(.overview) { OverviewView(app: app, host: $0) }
            } label: {
                Label { Text(.tabOverview) } icon: { Image(systemName: "square.grid.2x2") }
            }
            .badge(app.host?.needsAnswer ?? 0)
            Tab(value: AppTab.inbox) {
                stack(.inbox) { InboxView(host: $0) }
            } label: {
                Label { Text(.tabInbox) } icon: { Image(systemName: "tray.and.arrow.down") }
            }
            Tab(value: AppTab.repositories) {
                stack(.repositories) { RepositoriesView(host: $0) }
            } label: {
                Label { Text(.tabRepositories) } icon: { Image(systemName: "folder") }
            }
            Tab(value: AppTab.reviews) {
                stack(.reviews) { ReviewsView(host: $0) }
            } label: {
                Label { Text(.tabReviews) } icon: { Image(systemName: "text.bubble") }
            }
            Tab(value: AppTab.computers) {
                NavigationStack(path: path(.computers)) {
                    ComputersView(app: app).navigationDestination(for: Destination.self) {
                        destination($0)
                    }
                }
            } label: {
                Label { Text(.tabComputers) } icon: { Image(systemName: "desktopcomputer") }
            }
        }
    }

    private func stack<Content: View>(
        _ tab: AppTab, @ViewBuilder content: @escaping (HostModel) -> Content
    ) -> some View {
        NavigationStack(path: path(tab)) {
            Group {
                if let host = app.host {
                    content(host).modifier(HostChrome(app: app))
                } else {
                    EmptyNote(title: .noComputer, symbol: "desktopcomputer", detail: .noComputerDetail)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(Palette.background)
                }
            }
            .navigationDestination(for: Destination.self) {
                destination($0).modifier(HostChrome(app: app))
            }
        }
    }

    @ViewBuilder
    private func destination(_ destination: Destination) -> some View {
        switch destination {
        case .computer(let id): ComputerView(app: app, id: id)
        case .approval(let approval):
            if let host = app.host { ApprovalView(host: host, approval: approval) }
        case .toolCall(let call):
            if let host = app.host { ToolCallView(host: host, call: call) }
        case .run(let reference):
            if let host = app.host { RunView(host: host, reference: reference) }
        case .repository(let repository):
            if let host = app.host { RepositoryView(host: host, repository: repository) }
        case .review(let review):
            if let host = app.host { ReviewView(host: host, reference: review) }
        case .file(let file):
            if let host = app.host { FileDiffView(host: host, reference: file) }
        case .pullRequest(let review):
            if let host = app.host { PullRequestView(host: host, reference: review) }
        case .jobLog(let repository, let check):
            if let host = app.host { JobLogView(host: host, repository: repository, check: check) }
        case .newPullRequest(let repository):
            if let host = app.host { NewPullRequestView(host: host, repository: repository) }
        case .fileHistory(let file):
            if let host = app.host { FileHistoryView(host: host, reference: file) }
        case .pullText(let review):
            if let host = app.host { PullTextView(host: host, reference: review) }
        case .issues(let repository):
            if let host = app.host { IssuesView(host: host, repository: repository) }
        case .issue(let issue):
            if let host = app.host { IssueView(host: host, reference: issue) }
        case .history(let repository, let reference):
            if let host = app.host {
                HistoryView(host: host, repository: repository, reference: reference)
            }
        case .branches(let repository):
            if let host = app.host { BranchesView(host: host, repository: repository) }
        case .stashes(let repository):
            if let host = app.host { StashesView(host: host, repository: repository) }
        case .changes(let repository):
            if let host = app.host { ChangesView(host: host, repository: repository) }
        case .commit(let commit):
            if let host = app.host { CommitView(host: host, reference: commit) }
        }
    }

    private func path(_ tab: AppTab) -> Binding<[Destination]> {
        Binding(get: { app.paths[tab] ?? [] }, set: { app.paths[tab] = $0 })
    }
}

private struct HostChrome: ViewModifier {
    let app: AppModel

    func body(content: Content) -> some View {
        content
            .safeAreaInset(edge: .top, spacing: 0) {
                if let host = app.host, !host.isConnected {
                    ConnectionBanner(name: app.hostName, host: host)
                }
            }
            .overlay(alignment: .top) {
                if let host = app.host, let notice = host.notice {
                    NoticeBar(notice: notice) { host.notice = nil }
                }
            }
            .animation(.snappy, value: app.host?.notice)
            .animation(.snappy, value: app.host?.reachability)
    }
}

struct ConnectionBanner: View {
    let name: String
    let host: HostModel

    var body: some View {
        let state = host.reachability
        HStack(alignment: .firstTextBaseline, spacing: Spacing.large) {
            Image(systemName: state.symbol)
                .foregroundStyle(state.tone)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: Spacing.hairline) {
                Text(state.label).font(.subheadline.weight(.semibold))
                if let explanation = state.explanation {
                    Text(explanation).font(.footnote).foregroundStyle(Palette.muted)
                }
                if let taken = host.snapshot.takenAt {
                    HStack(spacing: Spacing.small) {
                        Text(.lastKnown).font(.caption).foregroundStyle(Palette.muted)
                        Ago(date: taken)
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, Spacing.page)
        .padding(.vertical, Spacing.medium)
        .background(Palette.surface, ignoresSafeAreaEdges: [])
        .overlay(alignment: .bottom) { Palette.border.frame(height: 1) }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(Text(verbatim: name))
        .accessibilityValue(Text(state.label))
        .accessibilityHint(state.explanation.map { Text($0) } ?? Text(verbatim: ""))
    }
}

struct NoticeBar: View {
    let notice: Notice
    let close: () -> Void

    private static let shownFor = Duration.seconds(4)

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Spacing.large) {
            Image(systemName: notice.isProblem ? "exclamationmark.triangle.fill" : "paperplane.fill")
                .foregroundStyle(notice.isProblem ? Palette.danger : Palette.success)
                .accessibilityHidden(true)
            Text(verbatim: notice.text)
                .font(.subheadline)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, Spacing.large)
            Button(action: close) {
                Image(systemName: "xmark").frame(minWidth: Spacing.touch, minHeight: Spacing.touch)
            }
            .accessibilityLabel(Text(.close))
        }
        .padding(.leading, Spacing.page)
        .background(Palette.surface, in: .rect(cornerRadius: Spacing.radius))
        .overlay { RoundedRectangle(cornerRadius: Spacing.radius).stroke(Palette.border) }
        .shadow(color: .black.opacity(0.2), radius: Spacing.large, y: Spacing.small)
        .padding(.horizontal, Spacing.page)
        .transition(.move(edge: .top).combined(with: .opacity))
        .task(id: notice.id) {
            AccessibilityNotification.Announcement(notice.text).post()
            guard !notice.isProblem else { return }
            do {
                try await Task.sleep(for: Self.shownFor)
                close()
            } catch { return }
        }
    }
}

struct LockCover: ViewModifier {
    let asksOwner: Bool
    @Environment(AppLock.self) private var lock
    @Environment(\.scenePhase) private var scenePhase

    func body(content: Content) -> some View {
        content.overlay {
            if lock.isLocked || (lock.isNeeded && scenePhase != .active && !asksOwner) {
                LockView(lock: lock)
            }
        }
    }
}

private struct LockView: View {
    let lock: AppLock

    var body: some View {
        VStack(spacing: Spacing.page) {
            Spacer()
            Image(systemName: "lock.fill")
                .font(.largeTitle)
                .foregroundStyle(Palette.accent)
                .accessibilityHidden(true)
            Text(.lockTitle).font(.title2.weight(.semibold))
            Spacer()
            WideButton(title: .lockOpen, role: .primary) { Task { await lock.uncover() } }
                .padding(Spacing.page)
                .opacity(lock.isLocked ? 1 : 0)
        }
        .frame(maxWidth: .infinity)
        .background(Palette.background)
        .accessibilityAddTraits(.isModal)
    }
}

private struct UnreadView: View {
    let app: AppModel
    @State private var asksDiscard = false

    var body: some View {
        ContentUnavailableView {
            Label { Text(.computersUnread) } icon: { Image(systemName: "key.slash") }
        } description: {
            Text(.computersUnreadDetail)
        } actions: {
            WideButton(title: .tryAgain, role: .primary) { app.readComputersAgain() }
            WideButton(title: .discardComputers, role: .dangerous) { asksDiscard = true }
                .confirmationDialog(
                    Text(.discardComputersQuestion), isPresented: $asksDiscard, titleVisibility: .visible
                ) {
                    Button(role: .destructive) { app.discardUnreadComputers() } label: { Text(.discardComputers) }
                } message: {
                    Text(.discardComputersDetail)
                }
        }
        .background(Palette.background)
    }
}

struct WelcomeView: View {
    let app: AppModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Spacing.page) {
                Image(systemName: "iphone.and.arrow.forward")
                    .font(.system(size: 44))
                    .foregroundStyle(Palette.accent)
                    .accessibilityHidden(true)
                Text(.welcomeTitle).font(.largeTitle.bold())
                Text(.welcomeDetail).foregroundStyle(Palette.muted)
                step(1, .welcomeStepOpen)
                step(2, .welcomeStepScan)
                step(3, .welcomeStepCompare)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(Spacing.page)
            .padding(.top, Spacing.page * 2)
        }
        .background(Palette.background)
        .safeAreaInset(edge: .bottom) {
            WideButton(title: .pairComputer, role: .primary) { app.startPairing() }
                .padding(Spacing.page)
        }
    }

    private func step(_ number: Int, _ text: LocalizedStringResource) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: Spacing.large) {
            Text(number, format: .number)
                .font(.headline.monospacedDigit())
                .foregroundStyle(Palette.accent)
            Text(text)
        }
    }
}
