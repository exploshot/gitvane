import SwiftUI

struct AgentStartSheet: View {
    let host: HostModel
    let request: AgentStartRequest
    let open: (RunReference) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var startsFlow: Bool
    @State private var options: CompanionAgentOptions?
    @State private var failure: Notice?
    @State private var branch = ""
    @State private var account: String?
    @State private var flow = ""

    private static let titleBytes = 256

    init(host: HostModel, request: AgentStartRequest, open: @escaping (RunReference) -> Void) {
        self.host = host
        self.request = request
        self.open = open
        _startsFlow = State(initialValue: request.startsFlow)
    }

    var body: some View {
        NavigationStack {
            List {
                if let failure {
                    Text(verbatim: failure.text)
                        .font(.callout)
                        .foregroundStyle(failure.isProblem ? Palette.danger : Palette.text)
                        .surfaceRow()
                }
                if let options { content(options) }
            }
            .page()
            .overlay {
                if options == nil && failure == nil { ProgressView() }
            }
            .safeAreaInset(edge: .bottom) { startBar }
            .navigationTitle(Text(.agentStart))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Text(.cancel) }
                }
            }
        }
        .presentationDetents([.large])
        .task(id: host.isConnected) { await load() }
    }

    private var titleKey: UnsentKey { UnsentKey(agentTitleIn: request.repository.id) }
    private var taskKey: UnsentKey { UnsentKey(agentTaskIn: request.repository.id) }
    private var title: String { host.unsent[titleKey]?.text ?? "" }
    private var instructions: String { host.unsent[taskKey]?.text ?? "" }

    private func text(for key: UnsentKey) -> Binding<String> {
        Binding(get: { host.unsent[key]?.text ?? "" }, set: { host.keep($0, for: key) })
    }

    private func load() async {
        guard host.isConnected else { return }
        do {
            let read = try await host.readAgents(request.repository.id)
            options = read
            failure = nil
            if !read.branches.contains(where: { $0.name == branch }) {
                branch = read.branches.first?.name ?? ""
            }
            if !read.flows.contains(where: { $0.id == flow && !$0.onComputer }) {
                flow = read.flows.first { !$0.onComputer }?.id ?? ""
            }
            if !read.accounts.contains(where: { $0.key == account }) { account = nil }
        } catch CompanionError.Refused(code: Refusal.malformedRequest) {
            failure = Notice(text: String(localized: .agentUpdateComputer), isProblem: true)
        } catch {
            failure = Notice(text: Refusal.text(of: error), isProblem: true)
        }
    }

    @ViewBuilder
    private func content(_ options: CompanionAgentOptions) -> some View {
        let computer = HostText.line(host.computer.name)
        switch options.place {
        case .notAllowed, .notChosen:
            Section { Text(.agentChooseOnComputer) }.surfaceRow()
        case .computer, .microVm:
            Section {
                Text(options.place == .microVm ? .agentRunsInMicroVm : .agentRunsAsYou(computer))
                    .foregroundStyle(options.place == .microVm ? Palette.text : Palette.warning)
                Fact(label: .factRepository, value: HostText.line(request.repository.name))
                if !options.ready { Text(.agentSetupOnComputer).foregroundStyle(Palette.danger) }
            }
            .surfaceRow()
            fields(options)
        }
    }

    @ViewBuilder
    private func fields(_ options: CompanionAgentOptions) -> some View {
        Section {
            Picker(selection: $startsFlow) {
                Text(.agentTask).tag(false)
                Text(.agentSavedFlow).tag(true)
            } label: {
                Text(.agentWhat)
            }
            .pickerStyle(.segmented)
            Picker(selection: $branch) {
                ForEach(options.branches, id: \.name) { Text(verbatim: HostText.line($0.name)).tag($0.name) }
            } label: {
                Text(.agentBaseBranch)
            }
            if UInt64(options.branches.count) < options.branchCount {
                Text(.listShortened(options.branches.count, Int(clamping: options.branchCount)))
                    .font(.caption).foregroundStyle(Palette.muted)
            }
            if startsFlow {
                Picker(selection: $flow) {
                    ForEach(options.flows.filter { !$0.onComputer }, id: \.id) {
                        Text(verbatim: HostText.line($0.name)).tag($0.id)
                    }
                } label: {
                    Text(.agentFlow)
                }
                if UInt64(options.flows.count) < options.flowCount {
                    Text(.listShortened(options.flows.count, Int(clamping: options.flowCount)))
                        .font(.caption).foregroundStyle(Palette.muted)
                }
            } else {
                Picker(selection: $account) {
                    Text(.agentAccountAutomatic).tag(String?.none)
                    ForEach(options.accounts, id: \.key) { account in
                        Text(verbatim: HostText.line(account.name)).tag(String?.some(account.key))
                    }
                } label: {
                    Text(.agentAccount)
                }
            }
            if let cost = cost(options) {
                Text(cost).font(.caption).foregroundStyle(Palette.warning)
            }
        }
        .surfaceRow()
        Section {
            TextField(text: text(for: titleKey)) { Text(.agentTitlePrompt) }
            TextField(text: text(for: taskKey), axis: .vertical) { Text(.agentTaskPrompt) }
                .lineLimit(4...10)
        } footer: {
            if title.utf8.count > Self.titleBytes || !ActionText.fits(instructions) {
                Text(.textTooLong).foregroundStyle(Palette.danger)
            }
        }
        .disabled(host.isActing)
        .surfaceRow()
        let onComputer = options.flows.filter(\.onComputer)
        if startsFlow && !onComputer.isEmpty {
            Section {
                ForEach(onComputer, id: \.id) { HostLine($0.name) }
            } header: {
                Text(.agentFlowsOnComputer)
            }
            .surfaceRow()
        }
    }

    private func cost(_ options: CompanionAgentOptions) -> LocalizedStringResource? {
        if startsFlow {
            return options.flows.contains { $0.id == flow && $0.paidByKey } ? .agentAccountPaidByKey : nil
        }
        if let account {
            return options.accounts.contains { $0.key == account && $0.paidByKey }
                ? .agentAccountPaidByKey : nil
        }
        return options.automaticPaidByKey ? .agentAutomaticPaidByKey : nil
    }

    private var work: CompanionAgentWork? {
        guard let options, options.mayStart,
            let base = options.branches.first(where: { $0.name == branch })
        else { return nil }
        let name = ActionText.trimmed(title)
        guard !name.isEmpty, name.utf8.count <= Self.titleBytes, ActionText.isSendable(instructions)
        else { return nil }
        let task = CompanionAgentTask(
            title: name, instructions: ActionText.trimmed(instructions), branch: base.name,
            branchHead: base.head, stamp: options.stamp)
        guard startsFlow else { return .startRun(task: task, account: account) }
        guard let chosen = options.flows.first(where: { $0.id == flow && !$0.onComputer }) else {
            return nil
        }
        return .startFlow(task: task, flow: chosen.id, version: chosen.version)
    }

    @ViewBuilder
    private var startBar: some View {
        if options?.mayStart == true {
            ActionBar {
                WideButton(title: .agentStart, role: .primary, isBusy: host.isActing, action: start)
                    .disabled(!host.isConnected || host.isActing || work == nil)
            }
        }
    }

    private func start() {
        guard let work else { return }
        let repository = request.repository.id
        Task {
            host.notice = nil
            if await host.startAgent(work, in: repository) {
                host.keep("", for: titleKey)
                let run = host.startedRun.flatMap { host.snapshot.run($0) }
                dismiss()
                if let run { open(RunReference(repository: repository, run: run)) }
            } else {
                let notice = host.notice
                await load()
                failure = notice
            }
        }
    }
}
