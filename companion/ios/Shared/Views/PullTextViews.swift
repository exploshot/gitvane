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
    @State private var title = ""
    @State private var text = ""
    @State private var start: Start?
    @State private var isOutdated = false
    @State private var isReading = false
    @Environment(\.dismiss) private var dismiss

    private struct Start: Equatable {
        let head: String
        let stamp: String
    }

    var body: some View {
        List {
            if let start {
                PullTextFields(title: $title, text: $text)
                if isOutdated {
                    Section {
                        Text(.pullTextMoved).font(.footnote).foregroundStyle(Palette.muted)
                        Button { Task { await read(keepingText: true) } } label: { Text(.pullTextReload) }
                            .disabled(isReading || !host.isConnected)
                    }
                    .surfaceRow()
                }
                Section {
                    WideButton(title: .commentSave, role: .primary, isBusy: host.isActing) {
                        save(start)
                    }
                    .disabled(
                        !PullLimits.fit(title: title, body: text) || host.isActing || isReading
                            || !host.isConnected)
                }
                .listRowBackground(Color.clear)
            }
        }
        .page()
        .overlay { if start == nil { unread } }
        .navigationTitle(Text(.pullEditText))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarVisibility(.hidden, for: .tabBar)
        .task(id: host.isConnected) {
            if start == nil { await read(keepingText: false) }
        }
    }

    @ViewBuilder private var unread: some View {
        if isReading {
            ProgressView()
        } else if case .onComputer = host.pulls[reference]?.text {
            EmptyNote(title: .pullEditText, symbol: "desktopcomputer", detail: .pullTextOnComputer)
        } else if host.isConnected {
            ContentUnavailableView {
                Label { Text(.pullTextUnread) } icon: { Image(systemName: "exclamationmark.triangle") }
            } actions: {
                Button { Task { await read(keepingText: false) } } label: { Text(.pullTextReload) }
            }
        } else {
            EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
        }
    }

    private func read(keepingText: Bool) async {
        guard host.isConnected, !isReading else { return }
        isReading = true
        defer { isReading = false }
        guard let pull = await host.refreshPull(reference),
            case .whole(let held, let body, let stamp) = pull.text
        else { return }
        if !keepingText {
            title = held
            text = body
        }
        start = Start(head: pull.head, stamp: stamp)
        isOutdated = false
    }

    private func save(_ start: Start) {
        let change = CompanionChange.setText(
            title: ActionText.trimmed(title), body: ActionText.trimmed(text), stamp: start.stamp)
        Task {
            if await host.change(change, on: reference, head: start.head) {
                dismiss()
            } else {
                isOutdated = true
            }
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
