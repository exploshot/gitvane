import SwiftUI

struct ApprovalView: View {
    let host: HostModel
    @State var approval: CompanionApproval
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
                ChoiceMeaning(choice: yes, symbol: "checkmark.circle")
                ChoiceMeaning(choice: no, symbol: "xmark.circle")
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
            DecisionBar(host: host, isCurrent: isCurrent, yes: yes, no: no) { approve in
                .decide(execution: approval.execution, revision: approval.revision, approve: approve)
            } done: {
                dismiss()
            }
        }
    }

    private var yes: Choice {
        Choice(
            title: .approve, question: .approveQuestion,
            meaning: String(localized: approval.state.approveMeaning), reason: .ownerApprove)
    }

    private var no: Choice {
        Choice(
            title: .reject, question: .rejectQuestion,
            meaning: String(localized: approval.state.rejectMeaning), reason: .ownerReject)
    }

    private var current: CompanionApproval? {
        host.snapshot.approvals.first { $0.execution == approval.execution }
    }

    private var isCurrent: Bool { current?.revision == approval.revision }
}
