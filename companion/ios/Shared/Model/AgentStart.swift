import Foundation

struct AgentStartRequest: Identifiable, Equatable {
    let id = UUID()
    let repository: CompanionRepository
    var startsFlow = false
}

extension CompanionAgentOptions {
    var mayStart: Bool {
        switch place {
        case .computer, .microVm: ready
        case .notAllowed, .notChosen: false
        }
    }

    func shows(_ work: CompanionAgentWork) -> Bool {
        switch work {
        case .startRun(let task, _, _):
            matches(task)
        case .startFlow(let task, let flow, let version):
            matches(task) && flows.contains { $0.id == flow && $0.version == version && !$0.onComputer }
        case .stopFlow(let execution, let revision), .resumeFlow(let execution, let revision):
            executions.contains { $0.execution == execution && $0.revision == revision }
        case .pauseRun, .resumeRun:
            false
        }
    }

    private func matches(_ task: CompanionAgentTask) -> Bool {
        stamp == task.stamp
            && branches.contains { $0.name == task.branch && $0.head == task.branchHead }
    }
}

extension CompanionAgentWork {
    var runsCode: Bool {
        switch self {
        case .startRun, .startFlow, .resumeRun, .resumeFlow: true
        case .pauseRun, .stopFlow: false
        }
    }
}
