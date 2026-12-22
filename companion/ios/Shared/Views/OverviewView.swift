import SwiftUI

struct OverviewView: View {
    let app: AppModel
    let host: HostModel

    private static let interval = Duration.seconds(10)

    var body: some View {
        let snapshot = host.snapshot
        List {
            if !snapshot.approvals.isEmpty {
                Section {
                    ForEach(snapshot.approvals, id: \.execution) { approval in
                        NavigationLink(value: Destination.approval(approval)) {
                            ApprovalRow(approval: approval, repository: snapshot.repositoryName(approval.repository))
                        }
                    }
                    .surfaceRow()
                } header: {
                    Text(.overviewApprovals)
                }
            }
            runs(.overviewWaiting, snapshot.waitingRuns)
            runs(.overviewFailed, snapshot.failedRuns)
            runs(.overviewActive, snapshot.activeRuns)
        }
        .page()
        .overlay {
            if snapshot.needsAnswer == 0, snapshot.activeRuns.isEmpty {
                if snapshot.takenAt != nil {
                    EmptyNote(title: .overviewClear, symbol: "checkmark.circle", detail: .overviewClearDetail)
                } else if host.isConnected {
                    ProgressView()
                } else {
                    EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
                }
            }
        }
        .navigationTitle(Text(.tabOverview))
        .toolbar {
            if app.computers.count > 1 {
                ToolbarItem(placement: .topBarTrailing) { computerMenu }
            }
        }
        .refreshable { await host.refresh() }
        .task(id: host.isConnected) {
            while !Task.isCancelled, host.isConnected {
                await host.refresh()
                do { try await Task.sleep(for: Self.interval) } catch { return }
            }
        }
    }

    private var computerMenu: some View {
        Menu {
            ForEach(app.computers) { computer in
                Button { app.use(computer) } label: {
                    if computer.id == host.computer.id {
                        Label { HostLine(computer.name) } icon: { Image(systemName: "checkmark") }
                    } else {
                        HostLine(computer.name)
                    }
                }
            }
        } label: {
            Image(systemName: "desktopcomputer")
        }
        .accessibilityLabel(Text(.switchComputer))
    }

    @ViewBuilder
    private func runs(_ title: LocalizedStringResource, _ runs: [RunReference]) -> some View {
        if !runs.isEmpty {
            Section {
                ForEach(runs) { reference in
                    NavigationLink(value: Destination.run(reference)) {
                        RunRow(run: reference.run, repository: host.snapshot.repositoryName(reference.repository))
                    }
                }
                .surfaceRow()
            } header: {
                Text(title)
            }
        }
    }
}

struct ApprovalRow: View {
    let approval: CompanionApproval
    let repository: String

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
            HostLine(approval.title).font(.body.weight(.medium)).lineLimit(2)
            MetaRow(date: Date(milliseconds: approval.updatedAtMs)) {
                Pill(text: approval.state.label, tone: Palette.warning)
                Text(verbatim: repository).font(.caption).foregroundStyle(Palette.muted)
            }
        }
        .padding(.vertical, Spacing.small)
        .accessibilityElement(children: .combine)
    }
}

struct RunRow: View {
    let run: CompanionRun
    var repository: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
            Text(verbatim: run.name).font(.body.weight(.medium)).lineLimit(2)
            MetaRow(date: Date(milliseconds: run.updatedAtMs)) {
                Pill(text: run.state.label, tone: run.state.tone)
                Text(verbatim: repository ?? String(localized: run.kind.label))
                    .font(.caption)
                    .foregroundStyle(Palette.muted)
            }
        }
        .padding(.vertical, Spacing.small)
        .accessibilityElement(children: .combine)
    }
}
