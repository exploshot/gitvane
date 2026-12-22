import SwiftUI

struct ToolCallView: View {
    let host: HostModel
    @State var call: CompanionToolCall
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let arguments = HostText.arguments(call.arguments)
        let hidden = Int(Int32(clamping: call.hiddenCharacters)) + arguments.cut
        List {
            if !isCurrent { StaleSection(current: current != nil) { if let current { call = current } } }
            Section {
                VStack(alignment: .leading, spacing: Spacing.medium) {
                    Text(verbatim: call.name).font(.title3.weight(.semibold))
                    Pill(text: .runIdle, tone: Palette.warning)
                }
                .padding(.vertical, Spacing.small)
                Fact(label: .factTool, value: HostText.line(call.tool), isCode: true)
                Fact(label: .factRepository, value: host.snapshot.repositoryName(call.repository))
                Fact(label: .factRun, value: call.run)
                time(.factAsked, call.askedAtMs)
                time(.factDenied, call.deadlineMs)
            }
            .surfaceRow()
            Section {
                if hidden > 0 {
                    Label {
                        VStack(alignment: .leading, spacing: Spacing.hairline) {
                            Text(.hiddenCharacters(hidden)).font(.callout.weight(.medium))
                            Text(.hiddenCharactersDetail).font(.footnote).foregroundStyle(Palette.muted)
                        }
                    } icon: {
                        Image(systemName: "eye.slash").foregroundStyle(Palette.warning)
                    }
                }
                Text(verbatim: arguments.shown)
                    .font(.footnote.monospaced())
                    .typesettingLanguage(.code)
                    .textSelection(.enabled)
            } header: {
                Text(.toolCallArguments)
            }
            .surfaceRow()
            Section {
                ChoiceMeaning(choice: yes(hidden: 0), symbol: "checkmark.circle")
                ChoiceMeaning(choice: no, symbol: "xmark.circle")
            } header: {
                Text(.approvalConsequence)
            }
            .surfaceRow()
        }
        .page()
        .navigationTitle(Text(.toolCallTitle))
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await host.refreshToolCalls() }
        .modifier(ReadsToolCalls(host: host))
        .toolbarVisibility(.hidden, for: .tabBar)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            DecisionBar(host: host, isCurrent: isCurrent, yes: yes(hidden: hidden), no: no) { approve in
                .decideToolCall(callId: call.callId, argumentSha256: call.argumentSha256, approve: approve)
            } done: {
                dismiss()
            }
        }
    }

    private var current: CompanionToolCall? {
        host.toolCalls.first { $0.callId == call.callId }
    }

    private var isCurrent: Bool { current?.argumentSha256 == call.argumentSha256 }

    private func yes(hidden: Int) -> Choice {
        let warning = hidden > 0 ? String(localized: .hiddenCharacters(hidden)) + "\n" : ""
        return Choice(
            title: .allowOnce, question: .allowOnceQuestion,
            meaning: warning + String(localized: .allowOnceMeaning), reason: .ownerAllowOnce)
    }

    private var no: Choice {
        Choice(
            title: .deny, question: .denyQuestion,
            meaning: String(localized: .denyMeaning), reason: .ownerDeny)
    }

    private func time(_ label: LocalizedStringResource, _ milliseconds: Int64) -> some View {
        LabeledContent { Ago(date: Date(milliseconds: milliseconds)) } label: {
            Text(label).font(.callout).foregroundStyle(Palette.muted)
        }
    }
}

struct ToolCallRow: View {
    let call: CompanionToolCall
    let repository: String
    var showsRun = true

    var body: some View {
        EntryRow(
            context: repository, date: Date(milliseconds: call.askedAtMs), title: call.name,
            detail: showsRun ? call.run : nil
        ) {
            Pill(text: .runIdle, tone: Palette.warning)
        }
    }
}

struct ReadsToolCalls: ViewModifier {
    let host: HostModel

    private static let interval = Duration.seconds(5)

    func body(content: Content) -> some View {
        content.task(id: host.isConnected) {
            while !Task.isCancelled, host.isConnected {
                await host.refreshToolCalls()
                do { try await Task.sleep(for: Self.interval) } catch { return }
            }
        }
    }
}
