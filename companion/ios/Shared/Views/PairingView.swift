import SwiftUI

struct PairingView: View {
    @Bindable var pairing: PairingModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Group {
                switch pairing.stage {
                case .scan: scan
                case .confirm(let code): confirm(code)
                case .connecting: progress(.pairingConnecting)
                case .comparing(let fingerprint): compare(fingerprint)
                case .failed(let reason): failed(reason)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Palette.background)
            .navigationTitle(Text(.pairComputer))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Text(.cancel) }
                }
            }
        }
        .tint(Palette.accent)
        .interactiveDismissDisabled()
        .modifier(LockCover(asksOwner: false))
        .onDisappear { pairing.cancel() }
    }

    private var scan: some View {
        VStack(spacing: Spacing.page) {
            CodeScanner { pairing.read($0) }
                .clipShape(.rect(cornerRadius: Spacing.radius))
            Text(.scanHint)
                .font(.callout)
                .foregroundStyle(Palette.muted)
                .multilineTextAlignment(.center)
            if let problem = pairing.scanProblem {
                Label { Text(verbatim: problem) } icon: { Image(systemName: "exclamationmark.triangle.fill") }
                    .font(.callout)
                    .foregroundStyle(Palette.danger)
            }
            PasteButton(payloadType: String.self) { pasted in
                Task { @MainActor in
                    if let link = pasted.first { pairing.read(link) }
                }
            }
            .buttonBorderShape(.capsule)
            .accessibilityHint(Text(.pasteHint))
        }
        .padding(Spacing.page)
    }

    private func confirm(_ code: PairingAddress) -> some View {
        Form {
            Section {
                Fact(label: .computerName, value: code.host)
                fingerprint(PhoneIdentity.fingerprint(ofNode: code.address.node), label: .computerFingerprint)
            } footer: {
                Text(.pairingComputerHint)
            }
            .surfaceRow()
            Section {
                TextField(text: $pairing.phoneName) { Text(.phoneName) }
            } header: {
                Text(.phoneName)
            } footer: {
                Text(.phoneNameHint)
            }
            .surfaceRow()
        }
        .page()
        .safeAreaInset(edge: .bottom) {
            WideButton(title: .pair, role: .primary) { pair(code) }
                .disabled(HostText.line(pairing.phoneName).isEmpty)
                .padding(Spacing.page)
        }
    }

    private func progress(_ text: LocalizedStringResource) -> some View {
        VStack(spacing: Spacing.page) {
            ProgressView().controlSize(.large)
            Text(text).foregroundStyle(Palette.muted)
        }
    }

    private func compare(_ value: String) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Spacing.page) {
                Text(.compareTitle).font(.title2.weight(.semibold))
                Text(verbatim: PhoneIdentity.grouped(value))
                    .font(.title3.monospaced().weight(.semibold))
                    .lineSpacing(Spacing.medium)
                    .speechSpellsOutCharacters()
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(Spacing.page)
                    .background(Palette.surface, in: .rect(cornerRadius: Spacing.radius))
                Text(.compareDetail).foregroundStyle(Palette.muted)
                HStack(spacing: Spacing.large) {
                    ProgressView()
                    Text(.compareWaiting).font(.callout)
                }
            }
            .padding(Spacing.page)
        }
    }

    private func failed(_ reason: String) -> some View {
        ContentUnavailableView {
            Label { Text(.pairingFailed) } icon: { Image(systemName: "link.badge.plus") }
        } description: {
            Text(verbatim: reason)
        }
        .safeAreaInset(edge: .bottom) {
            WideButton(title: .scanAgain, role: .primary) { pairing.scanAgain() }
                .padding(Spacing.page)
        }
    }

    private func fingerprint(_ value: String, label: LocalizedStringResource) -> some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
            Text(label).font(.callout).foregroundStyle(Palette.muted)
            Text(verbatim: PhoneIdentity.grouped(value))
                .font(.footnote.monospaced())
                .speechSpellsOutCharacters()
        }
        .accessibilityElement(children: .combine)
    }

    private func pair(_ code: PairingAddress) {
        Task { if await pairing.pair(code) { dismiss() } }
    }
}
