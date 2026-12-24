import SwiftUI

private enum PullLimits {
    static let textCharacters = 4_000
    static let titleCharacters = 200
    static let bytes = 14 * 1_024

    static func fit(title: String, body: String) -> Bool {
        let title = ActionText.trimmed(title)
        return !title.isEmpty && title.unicodeScalars.count <= titleCharacters
            && body.unicodeScalars.count <= textCharacters
            && title.utf8.count + body.utf8.count <= bytes
    }
}

struct PullTextSection: View {
    let pull: CompanionPullRequest
    let reference: ReviewReference

    var body: some View {
        Section {
            switch pull.text {
            case .whole:
                NavigationLink(value: Destination.pullText(reference)) { Text(.pullEditText) }
            case .onComputer:
                Text(.pullTextOnComputer).font(.footnote).foregroundStyle(Palette.muted)
            case nil:
                Text(.pullTextUpdate).font(.footnote).foregroundStyle(Palette.muted)
            }
        }
        .surfaceRow()
    }
}

struct PullTextView: View {
    let host: HostModel
    let reference: ReviewReference
    @State private var draft = PullTextDraft()
    @State private var isReading = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        List {
            if let start = draft.start {
                PullTextFields(title: $draft.title, text: $draft.body)
                if let notice = draft.notice { section(notice) }
                Section {
                    WideButton(title: .commentSave, role: .primary, isBusy: host.isActing) {
                        save(start)
                    }
                    .disabled(
                        !draft.isSavable || !PullLimits.fit(title: draft.title, body: draft.body)
                            || host.isActing || isReading || !host.isConnected)
                }
                .listRowBackground(Color.clear)
            }
        }
        .page()
        .overlay { if draft.start == nil { unread } }
        .navigationTitle(Text(.pullEditText))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarVisibility(.hidden, for: .tabBar)
        .task(id: host.isConnected) {
            if draft.start == nil { await read() }
        }
    }

    @ViewBuilder private func section(_ notice: PullTextDraft.Notice) -> some View {
        Section {
            switch notice {
            case .moved:
                note(.pullTextMoved)
                reload
            case .unsettled:
                note(.pullTextUnsettled)
                reload
            case .closed(.onComputer):
                note(.pullTextOnComputer)
                reload
            case .closed(.oldComputer):
                note(.pullTextUpdate)
                reload
            case .theirs(let version):
                note(.pullTextTheirs)
                Text(verbatim: HostText.revealed(version.title)).font(.headline)
                Text(verbatim: HostText.passage(version.body)).font(.callout)
                Button { draft.keepMine() } label: { Text(.pullTextKeepMine) }
                Button { draft.useTheirs() } label: { Text(.pullTextUseTheirs) }
            }
        }
        .surfaceRow()
    }

    private func note(_ text: LocalizedStringResource) -> some View {
        Text(text).font(.footnote).foregroundStyle(Palette.muted)
    }

    private var reload: some View {
        Button { Task { await read() } } label: { Text(.pullTextReload) }
            .disabled(isReading || !host.isConnected)
    }

    @ViewBuilder private var unread: some View {
        switch draft.source {
        case .closed(.onComputer):
            EmptyNote(title: .pullEditText, symbol: "desktopcomputer", detail: .pullTextOnComputer)
        case .closed(.oldComputer):
            EmptyNote(title: .pullEditText, symbol: "desktopcomputer", detail: .pullTextUpdate)
        case .notRead where host.isConnected:
            ProgressView()
        case .unreadable where isReading:
            ProgressView()
        case .unreadable where host.isConnected:
            ContentUnavailableView {
                Label { Text(.pullTextUnread) } icon: { Image(systemName: "exclamationmark.triangle") }
            } actions: {
                reload
            }
        case .notRead, .unreadable:
            EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
        case .open:
            EmptyView()
        }
    }

    private func read() async {
        guard host.isConnected, !isReading else { return }
        isReading = true
        defer { isReading = false }
        draft.read(await host.refreshPull(reference))
    }

    private func save(_ start: PullTextDraft.Version) {
        let title = ActionText.trimmed(draft.title)
        let body = ActionText.trimmed(draft.body)
        Task {
            let delivery = await host.saveText(title: title, body: body, over: start, on: reference)
            if draft.saved(delivery) { dismiss() }
        }
    }
}

struct NewPullRequestView: View {
    let host: HostModel
    let repository: CompanionRepository
    @State private var reading = Reading<CompanionPullBranches>()
    @State private var isOldComputer = false
    @State private var source = ""
    @State private var target = ""
    @State private var title = ""
    @State private var text = ""
    @State private var isDraft = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        List {
            if let branches = reading.value {
                if branches.mayCreate {
                    form(branches)
                } else {
                    Section { Text(.pullNewNoRight).font(.callout).foregroundStyle(Palette.muted) }
                        .surfaceRow()
                }
            }
        }
        .page()
        .overlay {
            if reading.value == nil {
                if isOldComputer {
                    EmptyNote(title: .pullNew, symbol: "arrow.up.circle", detail: .pullNewUpdate)
                } else if let problem = reading.problem {
                    ContentUnavailableView {
                        Label { Text(verbatim: problem) } icon: {
                            Image(systemName: "exclamationmark.triangle")
                        }
                    }
                } else if host.isConnected {
                    ProgressView()
                } else {
                    EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
                }
            }
        }
        .navigationTitle(Text(.pullNew))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarVisibility(.hidden, for: .tabBar)
        .task(id: host.isConnected) { await load() }
    }

    @ViewBuilder
    private func form(_ branches: CompanionPullBranches) -> some View {
        Section {
            branchPicker(.pullNewSource, selection: $source, names: branches.names)
            branchPicker(.pullNewTarget, selection: $target, names: branches.names)
        } footer: {
            Text(branches.cut ? .pullNewCut : .pullNewHint)
        }
        .surfaceRow()
        PullTextFields(title: $title, text: $text)
        Section {
            Toggle(isOn: $isDraft) { Text(.pullDraft) }
        }
        .surfaceRow()
        Section {
            WideButton(title: .pullNewCreate, role: .primary, isBusy: host.isActing) { create() }
                .disabled(
                    source.isEmpty || target.isEmpty || source == target
                        || !PullLimits.fit(title: title, body: text) || host.isActing
                        || !host.isConnected)
        }
        .listRowBackground(Color.clear)
    }

    private func branchPicker(
        _ label: LocalizedStringResource, selection: Binding<String>, names: [String]
    ) -> some View {
        Picker(selection: selection) {
            Text(.pullNewChoose).tag("")
            ForEach(names, id: \.self) { Text(verbatim: HostText.revealed($0)).tag($0) }
        } label: {
            Text(label)
        }
    }

    private func load() async {
        guard host.isConnected, reading.value == nil else { return }
        await reading.load {
            do {
                return try await host.connection.pullRequestBranches(repository: repository.id)
            } catch CompanionError.Refused(code: Refusal.malformedRequest) {
                isOldComputer = true
                throw CancellationError()
            }
        }
        if target.isEmpty, let preferred = reading.value?.defaultTarget { target = preferred }
    }

    private func create() {
        Task {
            let created = await host.openPullRequest(
                source, into: target, title: ActionText.trimmed(title), body: ActionText.trimmed(text),
                draft: isDraft, in: repository.id)
            if created { dismiss() }
        }
    }
}

private struct PullTextFields: View {
    @Binding var title: String
    @Binding var text: String

    private static let textHeight: CGFloat = 180

    var body: some View {
        Section {
            TextField(text: $title, axis: .vertical) { Text(.pullTitleField) }
        } header: {
            Text(.pullTitleField)
        }
        .surfaceRow()
        Section {
            TextEditor(text: $text)
                .frame(minHeight: Self.textHeight)
                .scrollContentBackground(.hidden)
                .accessibilityLabel(Text(.pullBodyField))
        } header: {
            Text(.pullBodyField)
        }
        .surfaceRow()
    }
}
