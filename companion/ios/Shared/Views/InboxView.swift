import SwiftUI

struct InboxView: View {
    let host: HostModel
    @State private var hasRead = false

    var body: some View {
        let inbox = host.snapshot.inbox
        List {
            if let inbox {
                group(.inboxReviewRequested, inbox.items.filter { $0.reason == .reviewRequested })
                group(.inboxYours, inbox.items.filter { $0.reason == .authored })
                if inbox.next != nil {
                    Section {
                        Button { Task { await host.moreInbox() } } label: {
                            Text(.listShowMore(inbox.items.count, Int(clamping: inbox.total)))
                        }
                        .disabled(!host.isConnected)
                    }
                    .surfaceRow()
                }
                if inbox.problem {
                    Section {
                        Text(.inboxProblem).font(.footnote).foregroundStyle(Palette.warning)
                    }
                    .surfaceRow()
                }
            }
        }
        .page()
        .overlay {
            if inbox?.items.isEmpty != false {
                if !hasRead, host.isConnected {
                    ProgressView()
                } else if let inbox {
                    EmptyNote(
                        title: inbox.neverLoaded ? .inboxNeverLoaded : .inboxEmpty, symbol: "tray",
                        detail: inbox.neverLoaded ? .inboxNeverLoadedDetail : .inboxEmptyDetail)
                } else {
                    EmptyNote(title: .nothingLoaded, symbol: "tray", detail: .nothingLoadedDetail)
                }
            }
        }
        .navigationTitle(Text(.tabInbox))
        .refreshable { await host.refreshInbox(asking: true) }
        .task(id: host.isConnected) {
            await host.refreshInbox(asking: false)
            hasRead = true
        }
    }

    @ViewBuilder
    private func group(_ title: LocalizedStringResource, _ items: [CompanionInboxItem]) -> some View {
        if !items.isEmpty {
            Section {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    if let repository = item.repository, item.stored {
                        let review = ReviewReference(repository: repository, number: item.number)
                        NavigationLink(value: Destination.review(review)) { InboxRow(item: item) }
                    } else {
                        InboxRow(item: item)
                    }
                }
                .surfaceRow()
            } header: {
                Text(title)
            }
        }
    }
}

private struct InboxRow: View {
    let item: CompanionInboxItem

    var body: some View {
        EntryRow(
            context: "\(HostText.line(item.repositoryName)) #\(item.number)",
            date: item.updatedAtSeconds.map { Date(timeIntervalSince1970: Double($0)) },
            title: HostText.line(item.title),
            detail: item.author.map { HostText.line($0) }
        ) {
            if item.draft { Pill(text: .pullDraft, tone: Palette.muted) }
            if let failing = item.failingChecks, failing > 0 {
                Pill(text: .failingChecks(Int(clamping: failing)), tone: Palette.danger)
            }
            if item.repository == nil {
                Pill(text: .inboxNotOpen, tone: Palette.muted)
            } else if !item.stored {
                Pill(text: .inboxNotStored, tone: Palette.muted)
            }
        }
    }
}
