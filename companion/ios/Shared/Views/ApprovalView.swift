import SwiftUI

struct ApprovalView: View {
    let host: HostModel
    @State var approval: CompanionApproval
    @State private var asks = false
    @State private var approves = true
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        List {
            if !isCurrent { StaleSection(current: current != nil) { if let current { approval = current } } }
            Section {
                VStack(alignment: .leading, spacing: Spacing.medium) {
                    HostLine(approval.title).font(.title3.weight(.semibold))
                    Pill(text: approval.state.label, tone: Palette.warning)
                }
                .padding(.vertical, Spacing.small)
                Fact(label: .factFlow, value: HostText.line(approval.flow))
                Fact(label: .factRepository, value: host.snapshot.repositoryName(approval.repository))
                Fact(label: .factTargetBranch, value: HostText.line(approval.targetBranch), isCode: true)
                LabeledContent {
                    Ago(date: Date(milliseconds: approval.updatedAtMs))
                } label: {
                    Text(.factUpdated).font(.callout).foregroundStyle(Palette.muted)
                }
            }
            .surfaceRow()
            Section {
                meaning(.approve, "checkmark.circle", approval.state.approveMeaning)
                meaning(.reject, "xmark.circle", approval.state.rejectMeaning)
            } header: {
                Text(.approvalConsequence)
            }
            .surfaceRow()
        }
        .page()
        .navigationTitle(Text(.approvalTitle))
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await host.refresh() }
        .toolbarVisibility(.hidden, for: .tabBar)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            ActionBar {
                WideButton(title: .reject, role: .dangerous) { ask(approve: false) }
                WideButton(title: .approve, role: .primary, isBusy: host.isActing) { ask(approve: true) }
            }
            .disabled(!host.isConnected || !isCurrent || host.isActing)
            .confirmationDialog(
                Text(approves ? .approveQuestion : .rejectQuestion), isPresented: $asks, titleVisibility: .visible
            ) {
                Button(role: approves ? nil : .destructive) { decide() } label: {
                    Text(approves ? .approve : .reject)
                }
            } message: {
                Text(approves ? approval.state.approveMeaning : approval.state.rejectMeaning)
            }
        }
    }

    private var current: CompanionApproval? {
        host.snapshot.approvals.first { $0.execution == approval.execution }
    }

    private var isCurrent: Bool { current?.revision == approval.revision }

    private func meaning(
        _ title: LocalizedStringResource, _ symbol: String, _ text: LocalizedStringResource
    ) -> some View {
        Label {
            VStack(alignment: .leading, spacing: Spacing.hairline) {
                Text(title).font(.callout.weight(.medium))
                Text(text).font(.footnote).foregroundStyle(Palette.muted)
            }
        } icon: {
            Image(systemName: symbol).foregroundStyle(Palette.muted)
        }
    }

    private func ask(approve: Bool) {
        approves = approve
        asks = true
    }

    private func decide() {
        let action = CompanionAction.decide(
            execution: approval.execution, revision: approval.revision, approve: approves)
        Task {
            if await host.perform(action, reason: approves ? .ownerApprove : .ownerReject) { dismiss() }
        }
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
