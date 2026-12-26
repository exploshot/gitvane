import Foundation
import Observation

enum AppTab: Hashable {
    case overview
    case inbox
    case repositories
    case reviews
    case computers
}

enum Destination: Hashable {
    case approval(CompanionApproval)
    case toolCall(CompanionToolCall)
    case run(RunReference)
    case repository(CompanionRepository)
    case review(ReviewReference)
    case file(ReviewFileReference)
    case pullRequest(ReviewReference)
    case jobLog(repository: String, check: CompanionCheck)
    case newPullRequest(CompanionRepository)
    case pullText(ReviewReference)
    case fileHistory(FileHistoryReference)
    case issues(CompanionRepository)
    case issue(IssueReference)
    case history(CompanionRepository, reference: String?)
    case branches(CompanionRepository)
    case stashes(CompanionRepository)
    case changes(CompanionRepository)
    case commit(CommitReference)
    case computer(Computer.ID)
}

@MainActor @Observable
final class AppModel {
    private(set) var computers: [Computer] = []
    private(set) var isUnread = false
    private(set) var host: HostModel?
    private(set) var problem: String?
    var tab = AppTab.overview
    var paths: [AppTab: [Destination]] = [:]
    var pairing: PairingModel?
    let lock: AppLock

    @ObservationIgnored let owner: any OwnerCheck
    @ObservationIgnored private let secrets: any SecretStore
    @ObservationIgnored private let files: SnapshotFiles
    @ObservationIgnored private let open: OpenConnection
    @ObservationIgnored private let sequences: SequenceBook
    @ObservationIgnored private let lossGrace: Duration
    @ObservationIgnored private var isInBackground = true

    init(
        secrets: any SecretStore, files: SnapshotFiles, owner: any OwnerCheck,
        open: @escaping OpenConnection, lossGrace: Duration = HostModel.lossGrace
    ) {
        self.lossGrace = lossGrace
        self.secrets = secrets
        self.files = files
        self.owner = owner
        self.open = open
        sequences = SequenceBook(secrets)
        lock = AppLock(owner)
        readComputers()
    }

    private func readComputers() {
        do {
            computers = try secrets.value([Computer].self, in: .computers) ?? []
            isUnread = false
        } catch {
            isUnread = true
        }
        guard let first = computers.first else { return }
        lock.close()
        use(first)
    }

    func readComputersAgain() {
        readComputers()
        Task { await lock.uncover() }
    }

    func discardUnreadComputers() {
        isUnread = false
        save()
    }

    func identity() throws -> PhoneIdentity {
        try PhoneIdentity(secrets)
    }

    func use(_ computer: Computer) {
        if let host, host.computer.id == computer.id, host.reachability != .revoked { return }
        do {
            attach(computer, try open(identity().key, computer.dialAddress))
        } catch {
            problem = Refusal.text(of: error)
        }
    }

    private func attach(_ computer: Computer, _ connection: any CompanionConnection) {
        host?.stop()
        paths = paths.filter { $0.key == .computers }
        let next = HostModel(
            computer, connection: connection, owner: owner, sequences: sequences, files: files,
            lossGrace: lossGrace)
        next.onAnswer = { [weak self] accepts in self?.mark(computer.id, revoked: !accepts) }
        next.onAddress = { [weak self] device in self?.move(computer.id, to: device) }
        host = next
        next.start()
        if computers.first?.id != computer.id { moveToFront(computer.id) }
    }

    func startPairing() {
        guard !isUnread else { return }
        pairing = PairingModel(open: open, identity: identity) { [weak self] computer, connection in
            self?.adopt(computer, connection)
        }
    }

    private func adopt(_ computer: Computer, _ connection: any CompanionConnection) {
        computers.removeAll { $0.id == computer.id }
        computers.insert(computer, at: 0)
        save()
        lock.isNeeded = true
        attach(computer, connection)
        tab = .overview
    }

    func rename(_ id: Computer.ID, to name: String) {
        change(id) { $0.name = HostText.line(name, limit: PairingModel.nameLimit) }
    }

    func setRelay(_ id: Computer.ID, to relay: String) {
        guard RelayAddress.problem(of: relay) == nil else { return }
        change(id) { $0.ownRelay = relay.isEmpty ? nil : relay }
        guard host?.computer.id == id, let computer = computer(id), !computer.revoked else { return }
        do {
            attach(computer, try open(identity().key, computer.dialAddress))
        } catch {
            problem = Refusal.text(of: error)
        }
    }

    private func mark(_ id: Computer.ID, revoked: Bool) {
        if computer(id)?.revoked != revoked { change(id) { $0.revoked = revoked } }
    }

    private func move(_ id: Computer.ID, to device: CompanionDeviceInfo) {
        guard var moved = computer(id) else { return }
        moved.move(to: device)
        if computer(id) != moved { change(id) { $0 = moved } }
        if host?.computer.id == id { host?.computer = moved }
    }

    func forget(_ id: Computer.ID) {
        if host?.computer.id == id {
            host?.stop()
            host = nil
        }
        discardSnapshot(id)
        computers.removeAll { $0.id == id }
        save()
        paths = [:]
        lock.isNeeded = !computers.isEmpty
        if host == nil, let next = computers.first { use(next) }
    }

    var hostName: String {
        host.flatMap { computer($0.computer.id)?.name } ?? ""
    }

    func computer(_ id: Computer.ID) -> Computer? {
        computers.first { $0.id == id }
    }

    private func moveToFront(_ id: Computer.ID) {
        guard let index = computers.firstIndex(where: { $0.id == id }) else { return }
        computers.insert(computers.remove(at: index), at: 0)
        save()
    }

    private func change(_ id: Computer.ID, _ edit: (inout Computer) -> Void) {
        guard let index = computers.firstIndex(where: { $0.id == id }) else { return }
        edit(&computers[index])
        save()
    }

    private func save() {
        do { try secrets.store(computers, in: .computers) } catch { problem = Refusal.text(of: error) }
    }

    private func discardSnapshot(_ id: Computer.ID) {
        guard let computer = computer(id) else { return }
        do { try files.remove(computer) } catch { problem = String(localized: .failureCacheKept) }
    }

    func clearProblem() {
        problem = nil
    }

    func enterBackground() {
        isInBackground = true
        lock.cover()
        host?.connection.suspend()
    }

    func enterForeground() {
        guard isInBackground else { return }
        isInBackground = false
        host?.resume()
        if isUnread { readComputersAgain() } else { Task { await lock.uncover() } }
    }
}
