import SwiftUI

struct IssuesView: View {
    let host: HostModel
    let repository: CompanionRepository

    @State private var closed = false
    @State private var mine = false
    @State private var search = ""
    @State private var list: CompanionIssueList?
    @State private var hasRead = false
    @State private var asked: Set<Asked> = []

    private static let typingPause = Duration.milliseconds(300)

    private struct Filter: Equatable {
        let closed: Bool
        let mine: Bool
        let search: String
        let isConnected: Bool
    }

    private struct Asked: Hashable {
        let closed: Bool
        let mine: Bool
        let change: UInt64?
    }

    private var lastChange: UInt64? {
        host.actions.filter { $0.capability == .writeIssues }.map(\.sequence).max()
    }

    var body: some View {
        List {
            filters
            if let list {
                Section {
                    ForEach(Array(list.issues.enumerated()), id: \.offset) { _, issue in
                        let reference = IssueReference(
                            repository: repository.id, tracker: issue.tracker, key: issue.key)
                        NavigationLink(value: Destination.issue(reference)) { IssueRow(issue: issue) }
                    }
                    if let next = list.next {
                        Button { Task { await more(from: next) } } label: {
                            Text(.listShowMore(list.issues.count, Int(clamping: list.total)))
                        }
                        .disabled(!host.isConnected)
                    }
                } footer: {
                    VStack(alignment: .leading, spacing: Spacing.small) {
                        if list.moreAtSource { Text(.issuesMoreAtSource) }
                        if list.problem { Text(.issuesProblem).foregroundStyle(Palette.warning) }
                    }
                }
                .surfaceRow()
            }
        }
        .page()
        .overlay {
            if list?.issues.isEmpty != false {
                if !hasRead, host.isConnected {
                    ProgressView()
                } else if let list {
                    EmptyNote(
                        title: .issuesEmpty, symbol: "checkmark.circle",
                        detail: list.neverLoaded ? .issuesNeverLoadedDetail : .issuesEmptyDetail)
                } else {
                    EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
                }
            }
        }
        .navigationTitle(Text(.issuesTitle))
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $search, prompt: Text(.issuesSearch))
        .refreshable { await load(asking: true) }
        .task(id: Filter(closed: closed, mine: mine, search: search, isConnected: host.isConnected)) {
            if !search.isEmpty {
                do { try await Task.sleep(for: Self.typingPause) } catch { return }
            }
            await load(asking: false)
            guard list?.neverLoaded == true, !Task.isCancelled,
                asked.insert(Asked(closed: closed, mine: mine, change: lastChange)).inserted
            else { return }
            await load(asking: true)
        }
    }

    private var filters: some View {
        Section {
            if closed || list?.offersClosed == true {
                Picker(selection: $closed) {
                    Text(.issueOpen).tag(false)
                    Text(.issueClosed).tag(true)
                } label: {
                    Text(.issuesState)
                }
                .pickerStyle(.segmented)
            }
            Toggle(isOn: $mine) { Text(.issuesAssignedToMe) }
        }
        .surfaceRow()
    }

    private func query(from: UInt32, asking: Bool) -> CompanionIssueQuery {
        CompanionIssueQuery(
            repository: repository.id, closed: closed, mine: mine,
            search: HostText.line(search), from: from, refresh: asking)
    }

    private func load(asking: Bool) async {
        let read = await host.issueList(query(from: 0, asking: asking))
        guard !Task.isCancelled else { return }
        list = read ?? list
        hasRead = true
    }

    private func more(from: UInt32) async {
        let asked = query(from: from, asking: false)
        guard var page = await host.issueList(asked), let held = list, held.next == from,
            asked == query(from: from, asking: false)
        else { return }
        page.issues = held.issues + page.issues
        list = page
    }
}

private struct IssueRow: View {
    let issue: CompanionIssueRow

    var body: some View {
        EntryRow(
            context: HostText.line(issue.key),
            date: issue.updatedAtSeconds.map { Date(timeIntervalSince1970: Double($0)) },
            title: HostText.line(issue.title),
            detail: issue.assignees.isEmpty ? nil : HostText.line(issue.assignees.joined(separator: ", "))
        ) {
            IssueState(issue: issue)
        }
    }
}

private struct IssueState: View {
    let issue: CompanionIssueRow

    var body: some View {
        HStack(spacing: Spacing.medium) {
            Pill(
                text: issue.open ? .issueOpen : .issueClosed,
                tone: issue.open ? Palette.success : Palette.muted)
            if let state = issue.state {
                HostLine(state).font(.caption).foregroundStyle(Palette.muted)
            }
        }
    }
}

struct IssueView: View {
    let host: HostModel
    let reference: IssueReference

    @State private var writing: WriteTarget?
    @State private var asked: CompanionIssueMove?
    @State private var asksMove = false
    @State private var hasRead = false

    var body: some View {
        List {
            if let issue {
                overview(issue)
                comments(issue)
                changes(issue)
            }
        }
        .page()
        .overlay {
            if issue == nil {
                if host.isConnected, !hasRead {
                    ProgressView()
                } else {
                    EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
                }
            }
        }
        .navigationTitle(Text(verbatim: HostText.line(reference.key)))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarVisibility(.hidden, for: .tabBar)
        .refreshable { await load() }
        .task(id: host.isConnected) { await load() }
        .sheet(item: $writing) { target in
            WriteSheet(host: host, target: target)
        }
        .alert(Text(.issueMoveQuestion), isPresented: $asksMove, presenting: asked) { move in
            Button {
                Task { _ = await host.changeIssue(.move(id: move.id), on: reference) }
            } label: {
                Text(verbatim: title(of: move))
            }
            Button(role: .cancel) {} label: { Text(.cancel) }
        } message: { move in
            Text(verbatim: title(of: move))
        }
    }

    private var issue: CompanionIssue? { host.issues[reference] }

    private var mayWrite: Bool {
        host.rights.contains { $0.capability == .writeIssues && $0.allowed }
    }

    private func load() async {
        await host.refreshIssue(reference)
        hasRead = true
    }

    private func title(of move: CompanionIssueMove) -> String {
        guard reference.tracker == nil else { return String(localized: .issueMoveTo(HostText.line(move.name))) }
        return switch move.id {
        case "close": String(localized: .issueClose)
        case "reopen": String(localized: .issueReopen)
        case "close-not-planned": String(localized: .issueCloseNotPlanned)
        default: HostText.line(move.name)
        }
    }

    private func overview(_ issue: CompanionIssue) -> some View {
        Section {
            VStack(alignment: .leading, spacing: Spacing.medium) {
                HostLine(issue.row.title).font(.title3.weight(.semibold))
                IssueState(issue: issue.row)
            }
            .padding(.vertical, Spacing.small)
            if let author = issue.author {
                Fact(label: .factAuthor, value: HostText.line(author))
            }
            if !issue.row.assignees.isEmpty {
                Fact(label: .factAssignees, value: HostText.line(issue.row.assignees.joined(separator: ", ")))
            }
            Fact(label: .factRepository, value: host.snapshot.repositoryName(reference.repository))
            if let description = issue.description {
                MarkdownText(description)
            }
        }
        .surfaceRow()
    }

    private func comments(_ issue: CompanionIssue) -> some View {
        Section {
            if issue.comments.isEmpty, !issue.missingComments {
                Text(.commentsEmpty).font(.callout).foregroundStyle(Palette.muted)
            }
            ForEach(Array(issue.comments.enumerated()), id: \.offset) { _, comment in
                VStack(alignment: .leading, spacing: Spacing.small) {
                    HStack(spacing: Spacing.medium) {
                        if let author = comment.author {
                            HostLine(author).font(.subheadline.weight(.semibold))
                        }
                        Ago(date: Date(timeIntervalSince1970: Double(comment.atSeconds)))
                    }
                    MarkdownText(comment.body)
                }
                .padding(.vertical, Spacing.small)
            }
        } header: {
            Text(.issueComments)
        } footer: {
            if issue.missingComments { Text(.issueCommentsMissing) }
        }
        .surfaceRow()
    }

    @ViewBuilder
    private func changes(_ issue: CompanionIssue) -> some View {
        let comments = issue.canComment && mayWrite
        if comments || !issue.moves.isEmpty {
            Section {
                if comments {
                    Button { writing = WriteTarget(commentOn: reference) } label: { Text(.issueWriteComment) }
                }
                ForEach(issue.moves, id: \.id) { move in
                    Button {
                        asked = move
                        asksMove = true
                    } label: {
                        Text(verbatim: title(of: move))
                    }
                }
            } footer: {
                if UInt64(issue.moves.count) < issue.moveCount {
                    Text(.listShortened(issue.moves.count, Int(clamping: issue.moveCount)))
                }
            }
            .disabled(!host.isConnected || host.isActing)
            .surfaceRow()
        } else if !mayWrite {
            Section {
                Text(.issueNoRight).font(.footnote).foregroundStyle(Palette.muted)
            }
            .surfaceRow()
        }
    }
}
