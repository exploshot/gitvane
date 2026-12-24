import SwiftUI

struct RunView: View {
    let host: HostModel
    let repository: String
    private let repositoryID: String
    @State private var watch: RunWatch
    @State private var instruction = ""
    @State private var asksCancel = false
    @State private var position = ScrollPosition(edge: .top)
    @State private var isAtEnd = true
    @FocusState private var isTyping: Bool

    private static let endTolerance: CGFloat = 40

    init(host: HostModel, reference: RunReference) {
        self.host = host
        repository = host.snapshot.repositoryName(reference.repository)
        repositoryID = reference.repository
        _watch = State(initialValue: RunWatch(host.snapshot.run(reference.id) ?? reference.run))
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(host.toolCalls.filter { $0.runId == watch.run.id }, id: \.callId) { call in
                    NavigationLink(value: Destination.toolCall(call)) {
                        HStack(spacing: Spacing.large) {
                            ToolCallRow(call: call, repository: repository, showsRun: false)
                            Image(systemName: "chevron.forward").foregroundStyle(Palette.muted)
                        }
                        .padding(Spacing.page)
                        .background(Palette.surface, in: .rect(cornerRadius: Spacing.radius))
                        .overlay { RoundedRectangle(cornerRadius: Spacing.radius).stroke(Palette.warning) }
                    }
                    .buttonStyle(.plain)
                    .padding(.bottom, Spacing.page)
                }
                header.padding(.bottom, Spacing.page)
                Text(.runOutput)
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(Palette.muted)
                    .padding(.bottom, Spacing.medium)
                    .accessibilityAddTraits(.isHeader)
                if watch.log.droppedLines {
                    Text(.runLinesDropped).font(.caption).foregroundStyle(Palette.warning)
                }
                if watch.log.lines.isEmpty {
                    Text(watch.hasEnded ? .runNoOutput : .runOutputWaiting)
                        .font(.callout)
                        .foregroundStyle(Palette.muted)
                }
                ForEach(watch.log.lines) { line in
                    Text(verbatim: line.text.isEmpty ? " " : line.text)
                        .font(.footnote.monospaced())
                        .typesettingLanguage(.code)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, 1)
                }
            }
            .padding(Spacing.page)
        }
        .scrollPosition($position)
        .defaultScrollAnchor(.bottom, for: .sizeChanges)
        .onScrollGeometryChange(for: Bool.self) {
            $0.visibleRect.maxY >= $0.contentSize.height - Self.endTolerance
        } action: { _, atEnd in
            isAtEnd = atEnd
        }
        .scrollDismissesKeyboard(.interactively)
        .background(Palette.background)
        .overlay(alignment: .bottomTrailing) { if !isAtEnd { newest } }
        .navigationTitle(Text(verbatim: watch.run.name))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarVisibility(.hidden, for: .tabBar)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if !watch.run.state.hasEnded { controls }
        }
        .task(id: host.isConnected) { await watch.follow(host) }
        .modifier(ReadsToolCalls(host: host))
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: Spacing.large) {
            Text(verbatim: watch.run.name).font(.title3.weight(.semibold))
            HStack(spacing: Spacing.medium) {
                Pill(text: watch.run.state.label, tone: watch.run.state.tone)
                Ago(date: Date(milliseconds: watch.run.updatedAtMs))
            }
            Divider()
            Fact(label: .factRepository, value: repository)
            Fact(label: .factKind, value: String(localized: watch.run.kind.label))
            if !watch.steps.isEmpty {
                Divider()
                DisclosureGroup {
                    VStack(alignment: .leading, spacing: Spacing.medium) {
                        ForEach(watch.steps, id: \.sequence) { step in stepRow(step) }
                    }
                    .padding(.top, Spacing.medium)
                } label: {
                    if let last = watch.steps.last { stepRow(last) }
                }
            }
        }
        .padding(Spacing.page)
        .background(Palette.surface, in: .rect(cornerRadius: Spacing.radius))
    }

    private func stepRow(_ step: CompanionRunStep) -> some View {
        Label {
            Text(step.kind.label).font(.callout).foregroundStyle(Palette.text)
        } icon: {
            Image(systemName: step.state.symbol).foregroundStyle(step.state.tone)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(step.kind.label))
        .accessibilityValue(Text(step.state.label))
    }

    private var newest: some View {
        Button { withAnimation { position.scrollTo(edge: .bottom) } } label: {
            Label { Text(.runNewest) } icon: { Image(systemName: "arrow.down") }
                .font(.footnote.weight(.semibold))
                .padding(.horizontal, Spacing.large)
                .frame(minHeight: Spacing.touch)
                .background(Palette.surface, in: .capsule)
                .overlay { Capsule().stroke(Palette.border) }
        }
        .padding(Spacing.page)
    }

    private var controls: some View {
        VStack(alignment: .leading, spacing: Spacing.small) {
            HStack(alignment: .bottom, spacing: Spacing.medium) {
                Button { asksCancel = true } label: {
                    Image(systemName: "stop.circle.fill")
                        .font(.title2)
                        .foregroundStyle(Palette.danger)
                        .frame(minWidth: Spacing.touch, minHeight: Spacing.touch)
                }
                .accessibilityLabel(Text(.cancelRun))
                pauseButton
                TextField(text: $instruction, axis: .vertical) { Text(.instructionPrompt) }
                    .lineLimit(1...5)
                    .focused($isTyping)
                    .padding(.horizontal, Spacing.large)
                    .padding(.vertical, Spacing.medium)
                    .frame(minHeight: Spacing.touch)
                    .background(Palette.surface, in: .rect(cornerRadius: Spacing.radius))
                    .overlay { RoundedRectangle(cornerRadius: Spacing.radius).stroke(Palette.border) }
                Button(action: send) {
                    Group {
                        if host.isActing { ProgressView() } else {
                            Image(systemName: "arrow.up.circle.fill").font(.title2)
                        }
                    }
                    .frame(minWidth: Spacing.touch, minHeight: Spacing.touch)
                }
                .disabled(!ActionText.isSendable(instruction))
                .accessibilityLabel(Text(.instructionSend))
            }
            if !ActionText.fits(instruction) {
                Text(.textTooLong).font(.caption).foregroundStyle(Palette.danger)
            }
        }
        .disabled(!host.isConnected || host.isActing)
        .confirmationDialog(
            Text(.cancelRunQuestion), isPresented: $asksCancel, titleVisibility: .visible
        ) {
            Button(role: .destructive) { cancel() } label: { Text(.cancelRun) }
        } message: {
            Text(.cancelRunDetail)
        }
        .padding(.horizontal, Spacing.medium)
        .padding(.vertical, Spacing.medium)
        .background(.bar)
    }

    @ViewBuilder
    private var pauseButton: some View {
        let run = watch.run
        let paused = run.state == .paused
        if (paused || run.state == .running)
            && host.rights.contains(where: { $0.capability == .startAgents && $0.allowed })
        {
            Button {
                let work: CompanionAgentWork =
                    paused
                    ? .resumeRun(runId: run.id, revision: run.revision)
                    : .pauseRun(runId: run.id, revision: run.revision)
                Task { _ = await host.controlAgent(work, in: repositoryID) }
            } label: {
                Image(systemName: paused ? "play.circle.fill" : "pause.circle.fill")
                    .font(.title2)
                    .frame(minWidth: Spacing.touch, minHeight: Spacing.touch)
            }
            .accessibilityLabel(Text(paused ? .agentResume : .agentPause))
        }
    }

    private func send() {
        let action = CompanionAction.triggerAgentStep(
            runId: watch.run.id, revision: watch.run.revision, text: ActionText.trimmed(instruction))
        isTyping = false
        Task {
            if await host.perform(action, reason: .ownerInstruct) { instruction = "" }
        }
    }

    private func cancel() {
        let action = CompanionAction.cancelRun(runId: watch.run.id, revision: watch.run.revision)
        Task { _ = await host.perform(action, reason: .ownerCancel) }
    }
}
