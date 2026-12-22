import SwiftUI

struct Choice {
    let title: LocalizedStringResource
    let question: LocalizedStringResource
    let meaning: String
    let reason: LocalizedStringResource
}

struct ChoiceMeaning: View {
    let choice: Choice
    let symbol: String

    var body: some View {
        Label {
            VStack(alignment: .leading, spacing: Spacing.hairline) {
                Text(choice.title).font(.callout.weight(.medium))
                Text(verbatim: choice.meaning).font(.footnote).foregroundStyle(Palette.muted)
            }
        } icon: {
            Image(systemName: symbol).foregroundStyle(Palette.muted)
        }
    }
}

struct DecisionBar: View {
    let host: HostModel
    let isCurrent: Bool
    let yes: Choice
    let no: Choice
    let action: (_ approve: Bool) -> CompanionAction
    let done: () -> Void
    @State private var asks = false
    @State private var approves = true

    var body: some View {
        let choice = approves ? yes : no
        ActionBar {
            WideButton(title: no.title, role: .dangerous) { ask(approve: false) }
            WideButton(title: yes.title, role: .primary, isBusy: host.isActing) { ask(approve: true) }
        }
        .disabled(!host.isConnected || !isCurrent || host.isActing)
        .confirmationDialog(Text(choice.question), isPresented: $asks, titleVisibility: .visible) {
            Button(role: approves ? nil : .destructive) {
                let action = action(approves)
                Task { if await host.perform(action, reason: choice.reason) { done() } }
            } label: {
                Text(choice.title)
            }
        } message: {
            Text(verbatim: choice.meaning)
        }
    }

    private func ask(approve: Bool) {
        approves = approve
        asks = true
    }
}

struct StaleSection: View {
    let current: Bool
    let show: () -> Void

    var body: some View {
        Section {
            Label {
                Text(current ? .staleChanged : .staleGone).font(.callout)
            } icon: {
                Image(systemName: "clock.arrow.circlepath").foregroundStyle(Palette.warning)
            }
            if current {
                Button(action: show) { Text(.staleShow) }
            }
        }
        .surfaceRow()
    }
}
