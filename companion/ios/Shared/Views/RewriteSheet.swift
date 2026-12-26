import SwiftUI

struct DeleteButton: View {
    let host: HostModel
    let repository: String
    let rewrite: CompanionRewrite

    var body: some View {
        Button { host.ask(rewrite, in: repository) } label: {
            Label { Text(.delete) } icon: { Image(systemName: "trash") }
        }
        .tint(Palette.danger)
        .disabled(!host.isConnected || host.isActing)
    }
}

struct DeleteAction: ViewModifier {
    let host: HostModel
    let repository: String
    let rewrite: CompanionRewrite
    var offered = true

    func body(content: Content) -> some View {
        if offered && host.workspaces[repository]?.mayRewrite == true {
            content
                .swipeActions { button }
                .contextMenu { button }
        } else {
            content
        }
    }

    private var button: some View {
        DeleteButton(host: host, repository: repository, rewrite: rewrite)
    }
}

struct RewriteSheet: View {
    let host: HostModel
    let request: RewriteRequest
    @Environment(\.dismiss) private var dismiss
    @State private var chosen: CompanionRewrite?
    @State private var shown: CompanionRewritePreview?
    @State private var failure: Notice?
    @State private var branches: [CompanionBranch] = []

    var body: some View {
        NavigationStack {
            List {
                if let failure {
                    Text(verbatim: failure.text)
                        .font(.callout)
                        .foregroundStyle(failure.isProblem ? Palette.danger : Palette.text)
                        .surfaceRow()
                } else if let shown, let rewrite {
                    summary(shown, of: rewrite)
                } else if rewrite == nil {
                    targets
                }
            }
            .page()
            .overlay {
                if failure == nil && shown == nil && (rewrite != nil || branches.isEmpty) {
                    ProgressView()
                }
            }
            .safeAreaInset(edge: .bottom) { confirmBar }
            .navigationTitle(Text(title))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Text(.cancel) }
                }
            }
        }
        .presentationDetents([.large])
        .task(id: rewrite) { await load() }
    }

    private var rewrite: CompanionRewrite? { chosen ?? request.rewrite }

    private var title: LocalizedStringResource {
        switch rewrite {
        case .deleteBranch: .deleteBranchTitle
        case .deleteTag: .deleteTagTitle
        case .deleteStash: .deleteStashTitle
        case .deleteWorktree: .deleteWorktreeTitle
        case .discard: .discardTitle
        case .rebase, nil: .rebaseTitle
        case .restack: .restack
        case .leasePush: .leasePush
        }
    }

    private func load() async {
        do {
            if let rewrite {
                shown = try await host.preview(rewrite, in: request.repository)
            } else {
                let refs = try await host.connection.refs(repository: request.repository)
                branches = refs.branches.filter { !$0.current }
            }
        } catch {
            failure = Notice(text: Refusal.text(of: error), isProblem: true)
        }
    }

    private var targets: some View {
        Section {
            ForEach(branches, id: \.reference) { branch in
                Button { chosen = .rebase(onto: branch.reference) } label: {
                    HostLine(branch.name).font(.callout.monospaced()).foregroundStyle(Palette.text)
                }
            }
        } header: {
            Text(.rebaseOnto)
        }
        .surfaceRow()
    }

    @ViewBuilder
    private func summary(_ preview: CompanionRewritePreview, of rewrite: CompanionRewrite) -> some View {
        Section {
            Text(meaning(of: rewrite)).font(.callout)
            if rewrite == .leasePush {
                Fact(
                    label: .factRepository,
                    value: host.snapshot.repositoryName(request.repository))
            }
            if !preview.name.isEmpty { HostLine(preview.name).font(.callout.monospaced()) }
            if let target = preview.target {
                HostLine(target).font(.caption.monospaced()).foregroundStyle(Palette.muted)
            }
            if preview.merged == true { Text(.previewMerged) }
            if preview.merged == false { Text(.previewNotMerged).foregroundStyle(Palette.warning) }
            if preview.protectionUnknown {
                Text(.previewProtectionUnknown).foregroundStyle(Palette.warning)
            }
            if preview.defaultBranch {
                Text(.previewDefaultBranch).foregroundStyle(Palette.warning)
            }
        }
        .surfaceRow()
        if !preview.files.isEmpty {
            Section {
                ForEach(Array(preview.files.enumerated()), id: \.offset) { _, file in
                    HostLine(file).font(.footnote.monospaced())
                }
            } header: {
                Text(heading(ofFiles: preview, for: rewrite))
            } footer: {
                if UInt64(preview.files.count) < preview.count {
                    Text(.listShortened(preview.files.count, Int(clamping: preview.count)))
                }
            }
            .surfaceRow()
        } else if preview.count > 0 {
            Section {
                ForEach(Array(preview.commits.enumerated()), id: \.offset) { _, commit in
                    VStack(alignment: .leading, spacing: Spacing.hairline) {
                        HostLine(commit.subject).font(.callout)
                        if let author = commit.author {
                            HostLine(author).font(.caption).foregroundStyle(Palette.muted)
                        }
                    }
                    .accessibilityElement(children: .combine)
                }
            } header: {
                Text(heading(of: preview))
            } footer: {
                if preview.commits.isEmpty {
                    Text(.previewTooLong)
                } else if UInt64(preview.commits.count) < preview.count {
                    Text(.listShortened(preview.commits.count, Int(clamping: preview.count)))
                }
            }
            .surfaceRow()
        }
    }

    private func heading(ofFiles preview: CompanionRewritePreview, for rewrite: CompanionRewrite)
        -> LocalizedStringResource
    {
        let count = Int(clamping: preview.count)
        return switch rewrite {
        case .restack: .previewBranches(count)
        case .deleteWorktree: .previewDeleted(count)
        case .deleteBranch, .deleteTag, .deleteStash, .discard, .rebase, .leasePush: .previewFiles(count)
        }
    }

    private func heading(of preview: CompanionRewritePreview) -> LocalizedStringResource {
        let count = Int(clamping: preview.count)
        return preview.more ? .previewMoreCommits(count) : .previewCommits(count)
    }

    private func meaning(of rewrite: CompanionRewrite) -> LocalizedStringResource {
        switch rewrite {
        case .deleteBranch: .deleteBranchMeaning
        case .deleteTag: .deleteTagMeaning
        case .deleteStash: .deleteStashMeaning
        case .deleteWorktree: .deleteWorktreeMeaning
        case .discard: .discardMeaning
        case .rebase: .rebaseMeaning
        case .restack: .restackMeaning
        case .leasePush: .leasePushMeaning
        }
    }

    private func verb(_ preview: CompanionRewritePreview, of rewrite: CompanionRewrite)
        -> LocalizedStringResource
    {
        let name = HostText.line(preview.name)
        return switch rewrite {
        case .deleteBranch, .deleteTag, .deleteStash, .deleteWorktree: .deleteNamed(name)
        case .discard(let file):
            file == nil ? .discardCount(Int(clamping: preview.count)) : .discardNamed(name)
        case .rebase: .rebaseOntoNamed(name)
        case .restack: .restackNamed(name)
        case .leasePush: .leasePushNamed(name)
        }
    }

    @ViewBuilder
    private var confirmBar: some View {
        if let shown, let rewrite, failure == nil {
            ActionBar {
                WideButton(title: verb(shown, of: rewrite), role: .dangerous, isBusy: host.isActing) {
                    Task {
                        host.notice = nil
                        if await host.rewrite(rewrite, shown: shown, in: request.repository) {
                            dismiss()
                        } else if let notice = host.notice {
                            failure = notice
                        }
                    }
                }
                .disabled(!host.isConnected || host.isActing)
            }
        }
    }
}
