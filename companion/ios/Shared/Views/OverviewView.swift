import SwiftUI

struct OverviewView: View {
    let app: AppModel
    let host: HostModel

    private static let interval = Duration.seconds(10)

    var body: some View {
        let snapshot = host.snapshot
        List {
            if !host.toolCalls.isEmpty {
                Section {
                    ForEach(host.toolCalls, id: \.callId) { call in
                        NavigationLink(value: Destination.toolCall(call)) {
                            ToolCallRow(call: call, repository: snapshot.repositoryName(call.repository))
                        }
                    }
                    .surfaceRow()
                } header: {
                    Text(.overviewToolCalls)
                }
            }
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
            if host.needsAnswer == 0, snapshot.activeRuns.isEmpty {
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
        EntryRow(
            context: repository, date: Date(milliseconds: approval.updatedAtMs),
            title: HostText.line(approval.title)
        ) {
            Pill(text: approval.state.label, tone: Palette.warning)
        }
    }
}

struct RunRow: View {
    let run: CompanionRun
    var repository: String?

    var body: some View {
        EntryRow(
            context: repository ?? String(localized: run.kind.label),
            date: Date(milliseconds: run.updatedAtMs), title: run.name
        ) {
            Pill(text: run.state.label, tone: run.state.tone)
        }
    }
}
