import SwiftUI

struct ComputersView: View {
    let app: AppModel

    var body: some View {
        List {
            Section {
                ForEach(app.computers) { computer in
                    NavigationLink(value: Destination.computer(computer.id)) {
                        ComputerRow(computer: computer, reachability: reachability(computer))
                    }
                }
                .surfaceRow()
            } footer: {
                Text(.computersFooter)
                if !DeviceOwnerCheck.hasPasscode { Text(.lockNoPasscode) }
            }
        }
        .page()
        .navigationTitle(Text(.tabComputers))
        .safeAreaInset(edge: .bottom) {
            WideButton(title: .pairAnother, role: .secondary) { app.startPairing() }
                .padding(.horizontal, Spacing.page)
                .padding(.bottom, Spacing.medium)
        }
    }

    private func reachability(_ computer: Computer) -> Reachability? {
        if computer.revoked { return .revoked }
        return app.host?.computer.id == computer.id ? app.host?.reachability : nil
    }
}

private struct ComputerRow: View {
    let computer: Computer
    let reachability: Reachability?

    var body: some View {
        HStack(spacing: Spacing.large) {
            Image(systemName: reachability?.symbol ?? "desktopcomputer")
                .foregroundStyle(reachability?.tone ?? Palette.muted)
                .frame(minWidth: Spacing.touch / 2)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: Spacing.hairline) {
                HostLine(computer.name).font(.body.weight(.medium)).lineLimit(2)
                Text(reachability?.label ?? .computerNotInUse)
                    .font(.caption)
                    .foregroundStyle(Palette.muted)
            }
        }
        .padding(.vertical, Spacing.small)
        .accessibilityElement(children: .combine)
    }
}

struct ComputerView: View {
    let app: AppModel
    let id: Computer.ID
    @State private var name = ""
    @State private var asksForget = false

    var body: some View {
        List {
            if let computer = app.computer(id) {
                connection(computer)
                names(computer)
                RelaySection(app: app, computer: computer)
                if let host { rights(host) }
                if let host { actions(host) }
                forget
            }
        }
        .page()
        .navigationTitle(Text(.computerTitle))
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { name = app.computer(id)?.name ?? "" }
        .refreshable { await host?.refresh() }
    }

    private var host: HostModel? {
        app.host.flatMap { $0.computer.id == id && app.computer(id)?.revoked == false ? $0 : nil }
    }

    @ViewBuilder
    private func connection(_ computer: Computer) -> some View {
        let reachability = computer.revoked ? Reachability.revoked : host?.reachability
        Section {
            if let reachability {
                Label {
                    VStack(alignment: .leading, spacing: Spacing.hairline) {
                        Text(reachability.label).font(.callout.weight(.medium))
                        if let explanation = reachability.explanation {
                            Text(explanation).font(.footnote).foregroundStyle(Palette.muted)
                        }
                    }
                } icon: {
                    Image(systemName: reachability.symbol).foregroundStyle(reachability.tone)
                }
            }
            if computer.revoked {
                Button { app.startPairing() } label: { Text(.pairAgain) }
                Button { app.use(computer) } label: { Text(.connectAgain) }
            } else if host == nil {
                Button { app.use(computer) } label: { Text(.useComputer) }
            }
            if let advice = host?.updateAdvice {
                Text(advice).font(.footnote).foregroundStyle(Palette.warning)
            }
        }
        .surfaceRow()
    }

    private func names(_ computer: Computer) -> some View {
        Section {
            LabeledContent {
                TextField(text: $name) { Text(.computerName) }
                    .multilineTextAlignment(.trailing)
                    .submitLabel(.done)
                    .onSubmit(rename)
            } label: {
                Text(.computerName).font(.callout).foregroundStyle(Palette.muted)
            }
            fingerprint(.computerFingerprint, PhoneIdentity.fingerprint(ofNode: computer.address.node))
        } footer: {
            Text(.pairedOn(computer.pairedAt.formatted(date: .abbreviated, time: .shortened)))
        }
        .surfaceRow()
    }

    private func fingerprint(_ label: LocalizedStringResource, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
            Text(label).font(.callout).foregroundStyle(Palette.muted)
            Text(verbatim: PhoneIdentity.grouped(value))
                .font(.footnote.monospaced())
                .textSelection(.enabled)
                .speechSpellsOutCharacters()
        }
        .accessibilityElement(children: .combine)
    }

    private func rights(_ host: HostModel) -> some View {
        Section {
            ForEach(host.rights, id: \.capability) { right in
                HStack(alignment: .firstTextBaseline, spacing: Spacing.large) {
                    Image(systemName: right.allowed ? "checkmark.circle.fill" : "minus.circle")
                        .foregroundStyle(right.allowed ? Palette.success : Palette.muted)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: Spacing.hairline) {
                        Text(right.capability.label).font(.callout)
                        HStack(spacing: Spacing.small) {
                            Text(right.allowed ? .rightAllowed : .rightDenied)
                                .font(.caption)
                                .foregroundStyle(Palette.muted)
                            Ago(date: right.asOf)
                        }
                    }
                }
                .accessibilityElement(children: .combine)
            }
        } header: {
            Text(.rightsTitle)
        } footer: {
            Text(.rightsFooter)
        }
        .surfaceRow()
    }

    private func actions(_ host: HostModel) -> some View {
        Section {
            if host.actions.isEmpty {
                Text(.actionsEmpty).font(.callout).foregroundStyle(Palette.muted)
            }
            ForEach(host.actions, id: \.sequence) { action in
                VStack(alignment: .leading, spacing: Spacing.small) {
                    HStack(spacing: Spacing.medium) {
                        Text(action.label).font(.callout.weight(.medium))
                        Spacer()
                        Pill(text: action.outcome.label, tone: action.outcome.tone)
                    }
                    HostLine(action.target)
                        .font(.caption.monospaced())
                        .foregroundStyle(Palette.muted)
                        .lineLimit(2)
                    if case .failed(let code) = action.outcome {
                        Text(verbatim: Refusal.text(for: code)).font(.footnote)
                    }
                    if case .noted(let note) = action.outcome {
                        Text(note.text).font(.footnote)
                    }
                    Ago(date: action.at)
                }
                .padding(.vertical, Spacing.hairline)
                .accessibilityElement(children: .combine)
            }
        } header: {
            Text(.actionsTitle)
        } footer: {
            if UInt64(host.actions.count) < host.actionCount {
                Text(.listShortened(host.actions.count, Int(clamping: host.actionCount)))
            }
        }
        .surfaceRow()
    }

    private var forget: some View {
        Section {
            Button(role: .destructive) { asksForget = true } label: { Text(.forget) }
                .confirmationDialog(
                    Text(.forgetQuestion), isPresented: $asksForget, titleVisibility: .visible
                ) {
                    Button(role: .destructive) { app.forget(id) } label: { Text(.forget) }
                } message: {
                    Text(.forgetDetail)
                }
        } footer: {
            Text(.forgetDetail)
        }
        .surfaceRow()
    }

    private func rename() {
        if HostText.line(name).isEmpty {
            name = app.computer(id)?.name ?? ""
        } else {
            app.rename(id, to: name)
        }
    }
}

private struct RelaySection: View {
    let app: AppModel
    let computer: Computer
    @State private var relay = ""

    private var entered: String { ActionText.trimmed(relay) }

    var body: some View {
        Section {
            TextField(text: $relay) { Text(verbatim: String(localized: .relayPlaceholder)) }
                .keyboardType(.URL)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .accessibilityLabel(Text(.relayTitle))
            if let problem = RelayAddress.problem(of: entered) {
                Text(problem).font(.footnote).foregroundStyle(Palette.danger)
            }
            Button { app.setRelay(computer.id, to: entered) } label: { Text(.relaySave) }
                .disabled(
                    RelayAddress.problem(of: entered) != nil || entered == (computer.ownRelay ?? ""))
        } header: {
            Text(.relayTitle)
        } footer: {
            Text(.relayFooter)
        }
        .surfaceRow()
        .onAppear { relay = computer.ownRelay ?? "" }
    }
}
