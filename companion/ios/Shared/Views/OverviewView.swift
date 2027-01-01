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
                } footer: {
                    if let count = snapshot.approvalCount, UInt64(snapshot.approvals.count) < count {
                        Text(.listShortened(snapshot.approvals.count, Int(clamping: count)))
                    }
                }
            }
            runs(.overviewWaiting, snapshot.waitingRuns)
            runs(.overviewFailed, snapshot.failedRuns)
            runs(.overviewActive, snapshot.activeRuns)
            attention(snapshot.repositoriesNeedingAttention)
        }
        .page()
        .overlay {
            if host.needsAnswer == 0, snapshot.activeRuns.isEmpty,
                snapshot.repositoriesNeedingAttention.isEmpty, snapshot.dashboardMore != true
            {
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
        .refreshable {
            await host.refresh()
            await host.refreshDashboard()
        }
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
    private func attention(_ rows: [CompanionDashboardRow]) -> some View {
        let isCut = host.snapshot.dashboardMore == true
        if !rows.isEmpty || isCut {
            Section {
                ForEach(rows, id: \.repository) { row in
                    let repository = CompanionRepository(id: row.repository, name: row.name)
                    NavigationLink(value: Destination.repository(repository)) { AttentionRow(row: row) }
                }
                .surfaceRow()
            } header: {
                Text(.overviewRepositories)
            } footer: {
                if isCut { Text(.dashboardShortened) }
            }
        }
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

private struct AttentionRow: View {
    let row: CompanionDashboardRow

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
            HostLine(row.name).font(.body.weight(.medium)).lineLimit(2)
            if let branch = row.branch {
                HostLine(branch).font(.caption.monospaced()).foregroundStyle(Palette.muted).lineLimit(1)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Spacing.medium) { states }
                VStack(alignment: .leading, spacing: Spacing.small) { states }
            }
        }
        .padding(.vertical, Spacing.small)
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder
    private var states: some View {
        if row.state == .unavailable {
            Pill(text: .repositoryUnavailable, tone: Palette.danger)
        }
        if row.conflicted > 0 {
            Pill(text: .conflictCount(Int(clamping: row.conflicted)), tone: Palette.danger)
        }
        if row.failingChecks > 0 {
            Pill(text: .failingPulls(Int(clamping: row.failingChecks)), tone: Palette.danger)
        }
        if row.waitingReviews > 0 {
            Pill(text: .waitingReviews(Int(clamping: row.waitingReviews)), tone: Palette.warning)
        }
        if row.changed > 0 {
            Pill(text: .changeCount(Int(clamping: row.changed)), tone: Palette.warning)
        }
        if let ahead = row.ahead, let behind = row.behind, ahead > 0 || behind > 0 {
            Pill(text: .aheadBehind(Int(ahead), Int(behind)), tone: Palette.muted)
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
