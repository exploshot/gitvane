import Foundation
import Testing

@testable import CompanionPreviewHost

private final class BundleMark {}

@MainActor
struct CompanionTests {
    private nonisolated static let node = String(repeating: "ab", count: 32)
    private nonisolated static let secret = String(repeating: "0f", count: 32)

    private nonisolated static func link(_ rest: String, version: String = "1") -> String {
        "gitvane://pair?v=\(version)&node=\(node)&secret=\(secret)" + rest
    }

    private func host(_ connection: FixtureConnection) async throws -> HostModel {
        let files = SnapshotFiles(folder: .temporaryDirectory.appending(path: UUID().uuidString))
        let host = HostModel(
            PreviewHost.computer, connection: connection, owner: FixtureOwner(),
            sequences: SequenceBook(FixtureSecrets()), files: files)
        host.start()
        while host.snapshot.takenAt == nil { try await Task.sleep(for: .milliseconds(5)) }
        return host
    }

    @Test func aRunWithItsResultReadyIsFinishedAndStillListens() {
        #expect(RunState.idle.group == .finished)
        #expect(!RunState.idle.hasEnded)
    }

    @Test func pairingAddressReadsWhatTheComputerWrites() throws {
        let code = try PairingAddress(
            Self.link("&name=GitVane+3f9a&relay=https%3A%2F%2Frelay.example%2F&addr=192.168.1.2%3A4000&addr=%5Bfe80%3A%3A1%5D%3A4001"))
        #expect(code.host == "GitVane 3f9a")
        #expect(code.secret == Self.secret)
        #expect(code.address.relay == "https://relay.example/")
        #expect(code.address.addresses == ["192.168.1.2:4000", "[fe80::1]:4001"])
    }

    @Test(arguments: [
        ("https://example.org", PairingRejection.notAPairingCode),
        ("gitvane://pair.example?v=1", .notAPairingCode),
        (link("&name=a&addr=10.0.0.1%3A1", version: "2"), .otherVersion),
        (link("&name=a&addr=10.0.0.1%3A1&v=1"), .otherVersion),
        (link("&name=a"), .damaged),
        (link("&name=a&addr=evil.example%3A80"), .damaged),
        (link("&name=a&addr=10.0.0.1%3A1&node=\(secret)"), .damaged),
        (link("&name=a&addr=10.0.0.1%3A1&relay=http%3A%2F%2Frelay.example"), .relayNotSecure),
    ])
    func pairingAddressRefusesTheRest(link: String, reason: PairingRejection) {
        #expect(throws: reason) { try PairingAddress(link) }
    }

    @Test func anUnreadListOfComputersIsReadAgainAndNeverReplaced() throws {
        let secrets = FixtureSecrets()
        try secrets.store([PreviewHost.computer], in: .computers)
        secrets.refuseReads(true)
        let app = AppModel(
            secrets: secrets, files: SnapshotFiles(folder: .temporaryDirectory), owner: FixtureOwner(answer: .declined),
            open: { _, _ in FixtureConnection() })
        app.startPairing()
        #expect(app.isUnread && app.pairing == nil)
        secrets.refuseReads(false)
        app.enterForeground()
        #expect(app.computers == [PreviewHost.computer])
        #expect(app.lock.isLocked)
    }

    @Test func thePhoneKeepsItsKeyAndItsNumbersRise() throws {
        #expect(try PhoneIdentity(Keychain()).key == PhoneIdentity(Keychain()).key)
        var ledger = SequenceLedger()
        let now = Date(timeIntervalSince1970: 1_000)
        #expect(ledger.next(at: now) == 1_000_000)
        #expect(ledger.next(at: now.addingTimeInterval(-500)) == 1_000_001)
        ledger.giveBack(1_000_000)
        #expect(ledger.next(at: now) == 1_000_002)
        ledger.giveBack(1_000_002)
        #expect(ledger.next(at: now.addingTimeInterval(9)) == 1_000_002)
        #expect(ledger.next(at: now) == 1_000_003)
        let kept = try SequenceBook(Keychain()).take()
        #expect(try SequenceBook(Keychain()).take() > kept)
    }

    @Test func aQuietReloadOfAReviewReportsNothing() async throws {
        let host = try await host(FixtureConnection())
        let unknown = ReviewReference(repository: "a", number: 999)
        await host.refreshSummary(unknown, reports: false)
        #expect(host.notice == nil)
        await host.refreshSummary(unknown)
        #expect(host.notice?.isProblem == true)
    }

    private static func comment(_ body: String, resolved: Bool? = nil, line: UInt64? = 1) -> CompanionReviewComment {
        CompanionReviewComment(
            author: "ada", body: body, path: "a.rs", line: line, thread: "t", resolved: resolved,
            createdAt: "2026-12-22T10:02:00Z", id: nil, canReply: false, canResolve: false,
            canEdit: false, canDelete: false)
    }

    @Test func onlyResolvedCommentsStartFolded() async throws {
        let host = try await host(FixtureConnection())
        let review = ReviewReference(repository: "a", number: 412)
        #expect(host.isFolded(Self.comment("done", resolved: true), in: review))
        #expect(!host.isFolded(Self.comment("open", resolved: false), in: review))
        #expect(!host.isFolded(Self.comment("plain"), in: review))
    }

    @Test func aFoldStaysOverAReloadAndAnEditedCommentStartsOpen() async throws {
        let host = try await host(FixtureConnection())
        let review = ReviewReference(repository: "a", number: 412)
        await host.refreshSummary(review)
        let first = try #require(host.summaries[review]?.comments)
        #expect(first.count > 2)
        host.fold(first, in: review, true)
        await host.refreshSummary(review)
        let again = try #require(host.summaries[review]?.comments)
        #expect(again.allSatisfy { host.isFolded($0, in: review) })
        host.fold([Self.comment("text")], in: review, true)
        #expect(host.isFolded(Self.comment("text", line: 9), in: review))
        #expect(!host.isFolded(Self.comment("text, edited"), in: review))
        #expect(!host.isFolded(Self.comment("text"), in: ReviewReference(repository: "a", number: 1)))
        host.fold([Self.comment("done", resolved: true)], in: review, false)
        #expect(!host.isFolded(Self.comment("done", resolved: true), in: review))
    }

    @Test func aRefusedActionIsNeverSentAgainByItself() async throws {
        let connection = FixtureConnection(answers: [
            .refused("companion_action_limit"), .refused("companion_state_changed"), .unanswered,
        ])
        let host = try await host(connection)
        let run = try #require(host.snapshot.run("a1"))
        let action = CompanionAction.cancelRun(runId: run.id, revision: run.revision)
        for expected in ["companion_action_limit", "companion_state_changed"] {
            #expect(await !host.perform(action, reason: .ownerCancel))
            #expect(host.notice?.text == Refusal.text(for: expected))
        }
        #expect(await !host.perform(action, reason: .ownerCancel))
        #expect(host.notice?.text == Refusal.text(of: CompanionError.Unanswered))
        let sent = await connection.acted.map(\.sequence)
        try #require(sent.count == 3)
        #expect(sent[0] == sent[1])
        #expect(sent[1] < sent[2])
    }

    private static let reviewed = ReviewReference(repository: "a", number: 412)
    private static let reviewedHead = "8c41f0be2277"
    private static let commented = UnsentKey(
        reviewed, .lines(CompanionAnchor(path: "a.rs", oldSide: false, line: 3, start: nil)))

    private func writer(_ connection: FixtureConnection, files: SnapshotFiles? = nil) async throws
        -> HostModel
    {
        let files = files
            ?? SnapshotFiles(folder: .temporaryDirectory.appending(path: UUID().uuidString))
        let host = HostModel(
            PreviewHost.computer, connection: connection, owner: FixtureOwner(),
            sequences: SequenceBook(FixtureSecrets()), files: files)
        host.start()
        while host.snapshot.takenAt == nil { try await Task.sleep(for: .milliseconds(5)) }
        await host.refreshSummary(Self.reviewed)
        return host
    }

    private func comment(on host: HostModel) async -> Bool {
        let anchor = CompanionAnchor(path: "a.rs", oldSide: false, line: 3, start: nil)
        return await host.write(
            .addDraft(anchor: anchor, body: "why?"), on: Self.reviewed, head: Self.reviewedHead,
            keeping: Self.commented)
    }

    @Test func aRangeStaysInItsHunkAndTakesTheSideOfItsLastLine() throws {
        func line(_ kind: DiffLineKind, _ old: UInt32?, _ new: UInt32?) -> CompanionDiffLine {
            CompanionDiffLine(kind: kind, oldLine: old, newLine: new, text: "x", cut: false)
        }
        let lines = [
            line(.hunk, nil, nil), line(.context, 1, 1), line(.deletion, 2, nil),
            line(.addition, nil, 2), line(.hunk, nil, nil), line(.context, 9, 9),
        ]
        func anchor(_ first: Int, _ last: Int) -> CompanionAnchor? {
            LineSelection(path: "a.rs", lines: lines, from: first, to: last)?.anchor
        }
        #expect(anchor(3, 5) == CompanionAnchor(path: "a.rs", oldSide: false, line: 2, start: nil))
        #expect(anchor(3, 1) == CompanionAnchor(path: "a.rs", oldSide: false, line: 2, start: 1))
        #expect(LineSelection(path: "a.rs", lines: lines, from: 2, to: 3)?.rows == 3...3)
        #expect(anchor(1, 2) == CompanionAnchor(path: "a.rs", oldSide: true, line: 2, start: 1))
        #expect(anchor(5, 3)?.line == 9 && anchor(5, 3)?.start == nil)
        #expect(anchor(0, 1) == nil)
    }

    @Test func aSubmissionSavedByAnEarlierAppIsStillRead() throws {
        let folder = URL.temporaryDirectory.appending(path: UUID().uuidString)
        let files = SnapshotFiles(folder: folder)
        let action = CompanionAction.review(
            repository: "a", number: 412, head: "head",
            write: .submit(verdict: .requestChanges, body: "why", revision: nil, mergeShown: false))
        let saved = [
            Self.commented: Unsent(
                text: "why", attempt: .init(sequence: 7, action: action, text: "why", isUnknown: true))
        ]
        try files.writeUnsent(saved, of: PreviewHost.computer)
        let file = folder.appending(path: PreviewHost.computer.id).appendingPathExtension("unsent.json")
        let older = try String(contentsOf: file, encoding: .utf8)
            .replacing("\"mergeShown\":false,", with: "").replacing(",\"mergeShown\":false", with: "")
        try #require(!older.contains("mergeShown"))
        try Data(older.utf8).write(to: file)

        #expect(try files.readUnsent(PreviewHost.computer) == saved)
    }

    @Test func unsentTextIsStillThereAfterARestart() async throws {
        let files = SnapshotFiles(folder: .temporaryDirectory.appending(path: UUID().uuidString))
        let first = try await writer(FixtureConnection(), files: files)
        first.keep("half a thought", for: Self.commented)
        first.stop()
        let second = try await writer(FixtureConnection(), files: files)
        #expect(second.unsent[Self.commented]?.text == "half a thought")
        try files.remove(PreviewHost.computer)
        #expect(try files.readUnsent(PreviewHost.computer).isEmpty)
    }

    @Test func aCommentWhoseAnswerWasLostIsNotSentTwice() async throws {
        let connection = FixtureConnection(answers: [.answerAndReadLost])
        let host = try await writer(connection)
        host.keep("why?", for: Self.commented)
        #expect(await !comment(on: host))
        #expect(host.unsent[Self.commented]?.text == "why?")
        #expect(await comment(on: host))
        #expect(await connection.acted.count == 1)
        #expect(host.unsent[Self.commented] == nil)
    }

    private final class CountingOwner: OwnerCheck, @unchecked Sendable {
        private(set) var faces = 0
        private(set) var others = 0
        var answer = OwnerAnswer.confirmed

        func confirm(_ reason: String) async -> OwnerAnswer {
            others += 1
            return .confirmed
        }

        func confirmByBiometry(_ reason: String) async -> OwnerAnswer {
            faces += 1
            return answer
        }
    }

    private func merger(_ connection: FixtureConnection, owner: CountingOwner) async throws -> HostModel {
        let files = SnapshotFiles(folder: .temporaryDirectory.appending(path: UUID().uuidString))
        let host = HostModel(
            PreviewHost.computer, connection: connection, owner: owner,
            sequences: SequenceBook(FixtureSecrets()), files: files)
        host.start()
        while host.snapshot.takenAt == nil { try await Task.sleep(for: .milliseconds(5)) }
        await host.refreshPull(Self.reviewed)
        return host
    }

    private func merge(on host: HostModel) async -> Bool {
        await host.change(
            .merge(method: .merge, targetBranch: "main"), on: Self.reviewed,
            head: FixtureWorld.openPull.head)
    }

    @Test func everyMergeAsksForFaceIDAgain() async throws {
        let connection = FixtureConnection(answers: [.refused("companion_checks_not_green")])
        let owner = CountingOwner()
        let host = try await merger(connection, owner: owner)
        #expect(await !merge(on: host))
        #expect(await merge(on: host))
        #expect((owner.faces, owner.others) == (2, 0))
    }

    @Test func aBranchIsDeletedOnlyAfterFaceID() async throws {
        let connection = FixtureConnection()
        let owner = CountingOwner()
        let host = try await merger(connection, owner: owner)
        let repository = FixtureWorld.busy.repositories[0].id
        let rewrite = CompanionRewrite.deleteBranch(reference: "refs/heads/main")
        let shown = try await host.preview(rewrite, in: repository)
        owner.answer = .declined
        #expect(await !host.rewrite(rewrite, shown: shown, in: repository))
        #expect(await connection.acted.isEmpty)
        owner.answer = .confirmed
        #expect(await host.rewrite(rewrite, shown: shown, in: repository))
        #expect((owner.faces, owner.others) == (2, 0))
        #expect(await connection.acted.count == 1)
    }

    @Test func theRemoteIsOverwrittenOnlyWithItsOwnRightAndAfterFaceID() async throws {
        var rewriteOnly = FixtureWorld.workspace
        rewriteOnly.mayOverwrite = false
        let overwrite = CompanionRepositoryWork.rewrite(rewrite: .leasePush, stamp: "shown")
        #expect(FixtureWorld.workspace.allows(overwrite))
        #expect(!rewriteOnly.allows(overwrite))

        let connection = FixtureConnection()
        let owner = CountingOwner()
        let host = try await merger(connection, owner: owner)
        let repository = FixtureWorld.busy.repositories[0].id
        let shown = try await host.preview(.leasePush, in: repository)
        owner.answer = .declined
        #expect(await !host.rewrite(.leasePush, shown: shown, in: repository))
        #expect(await connection.acted.isEmpty)
        owner.answer = .confirmed
        #expect(await host.rewrite(.leasePush, shown: shown, in: repository))
        #expect((owner.faces, owner.others) == (2, 0))
    }

    @Test func aDoubleTapMergesOnce() async throws {
        let connection = FixtureConnection()
        let owner = CountingOwner()
        let host = try await merger(connection, owner: owner)
        async let first = merge(on: host)
        async let second = merge(on: host)
        let answers = await [first, second]
        #expect(answers.filter { $0 }.count == 1)
        #expect(await connection.acted.count == 1)
        #expect(owner.faces == 1)
    }

    @Test func aCommentThatNeverArrivedIsSentAgainWithTheSameNumber() async throws {
        let connection = FixtureConnection(answers: [.unanswered])
        let host = try await writer(connection)
        host.keep("why?", for: Self.commented)
        #expect(await !comment(on: host))
        #expect(await comment(on: host))
        let sent = await connection.acted.map(\.sequence)
        try #require(sent.count == 2)
        #expect(sent[0] == sent[1])
    }

    @Test func aCommentTheComputerCouldNotWriteKeepsItsText() async throws {
        let connection = FixtureConnection(answers: [.failed("companion_commits_missing")])
        let host = try await writer(connection)
        host.keep("why?", for: Self.commented)
        #expect(await !comment(on: host))
        #expect(host.notice?.text == Refusal.text(for: "companion_commits_missing"))
        #expect(host.unsent[Self.commented] == Unsent(text: "why?"))
    }

    @Test func aReplyWithAWordAddedAfterALostAnswerIsNotPostedASecondTime() async throws {
        let connection = FixtureConnection(answers: [.answerAndReadLost])
        let host = try await writer(connection)
        host.keep("why?", for: Self.commented)
        #expect(await !comment(on: host))
        host.keep("why? please", for: Self.commented)
        let longer = CompanionWrite.reply(thread: "t1", body: "why? please")
        #expect(await !host.write(longer, on: Self.reviewed, head: Self.reviewedHead, keeping: Self.commented))
        #expect(await connection.acted.count == 1)
        #expect(host.unsent[Self.commented] == Unsent(text: "why? please"))
        #expect(host.notice?.text == String(localized: .earlierSent))
    }

    @Test func aReviewWhoseAnswerWasLostIsNotSubmittedAgainWhenTheDraftIsGone() async throws {
        let connection = FixtureConnection(answers: [.answerAndReadLost])
        let host = try await writer(connection)
        let summary = UnsentKey(Self.reviewed, .summary)
        host.keep("looks good", for: summary)
        func submit(_ revision: String?) async -> Bool {
            await host.write(
                .submit(
                    verdict: .comment, body: "looks good", revision: revision, mergeShown: false), on: Self.reviewed,
                head: Self.reviewedHead, keeping: summary)
        }
        #expect(await !submit("r1"))
        #expect(await submit(nil))
        #expect(await submit(nil))
        #expect(await connection.acted.count == 1)
        #expect(host.unsent[summary] == nil)
    }

    @Test func aReviewOfANewerCommitIsNotTakenForTheOneSentBefore() async throws {
        let connection = FixtureConnection(answers: [.answerAndReadLost])
        let host = try await writer(connection)
        let summary = UnsentKey(Self.reviewed, .summary)
        host.keep("looks good", for: summary)
        func submit(on head: String) async -> Bool {
            await host.write(
                .submit(
                    verdict: .comment, body: "looks good", revision: nil, mergeShown: false), on: Self.reviewed,
                head: head, keeping: summary)
        }
        #expect(await !submit(on: Self.reviewedHead))
        await connection.push(head: "9d52a1cf3388")
        await host.refreshSummary(Self.reviewed)
        #expect(await !submit(on: "9d52a1cf3388"))
        #expect(await connection.acted.count == 1)
        #expect(await submit(on: "9d52a1cf3388"))
        #expect(await connection.acted.count == 2)
    }

    @Test func textTypedAfterTheSentOneStaysWhenTheEarlierOneTurnsOutSent() async throws {
        let connection = FixtureConnection(answers: [.answerAndReadLost])
        let host = try await writer(connection)
        host.keep("why?", for: Self.commented)
        #expect(await !comment(on: host))
        host.keep("and the tests?", for: Self.commented)
        #expect(await host.settleEarlier(Self.commented))
        #expect(host.unsent[Self.commented] == Unsent(text: "and the tests?"))
    }

    @Test func anOwnRelayWithUserInfoIsRefused() {
        #expect(RelayAddress.problem(of: "https://user@relay.example") != nil)
        #expect(RelayAddress.problem(of: "https://relay.example") == nil)
    }

    @Test func aPullRequestWhoseAnswerWasLostIsNotCreatedTwice() async throws {
        let connection = FixtureConnection(answers: [.answerAndReadLost])
        let host = try await writer(connection)
        func create() async -> Bool {
            await host.openPullRequest(
                "fix/pairing", into: "main", title: "Fix", body: "", draft: false, in: "a")
        }
        #expect(await !create())
        #expect(await create())
        #expect(await connection.acted.count == 1)
    }

    private static let held = PullTextDraft.Version(
        head: "8c41f0be2277", stamp: "stamp", title: "Page the commit graph",
        body: "Loads the graph in pages of 500 commits.")

    private func saveText(on host: HostModel) async -> Delivery {
        await host.saveText(title: "Mine", body: "", over: Self.held, on: Self.reviewed)
    }

    @Test func onlyADefiniteStaleRefusalSaysTheSaveDidNotGoThrough() async throws {
        let cases: [(FixtureConnection.Answer, PullTextDraft.Notice?)] = [
            (.refused(Refusal.stateChanged), .moved),
            (.failed(Refusal.stateChanged), .moved),
            (.refused(Refusal.outcomeUnknown), .unsettled),
            (.failed(Refusal.outcomeUnknown), .unsettled),
            (.answerAndReadLost, .unsettled),
            (.staysOpen, .unsettled),
            (.refused(Refusal.repositoryBusy), nil),
        ]
        for (answer, expected) in cases {
            let host = try await merger(
                FixtureConnection(answers: [answer]), owner: CountingOwner())
            var draft = PullTextDraft()
            draft.read(FixtureWorld.openPull)
            let delivery = await saveText(on: host)
            let dismisses = draft.saved(delivery)
            #expect(!dismisses)
            #expect(draft.notice == expected)
        }
    }

    @Test func aCancelledOwnerCheckShowsNothingAfterASave() async throws {
        let connection = FixtureConnection()
        let files = SnapshotFiles(folder: .temporaryDirectory.appending(path: UUID().uuidString))
        let host = HostModel(
            PreviewHost.computer, connection: connection, owner: FixtureOwner(answer: .declined),
            sequences: SequenceBook(FixtureSecrets()), files: files)
        host.start()
        while host.snapshot.takenAt == nil { try await Task.sleep(for: .milliseconds(5)) }
        await host.refreshPull(Self.reviewed)
        var draft = PullTextDraft()
        draft.read(FixtureWorld.openPull)
        let delivery = await saveText(on: host)
        #expect(delivery == .notSent)
        let dismisses = draft.saved(delivery)
        #expect(!dismisses)
        #expect(draft.notice == nil)
        #expect(await connection.acted.isEmpty)
    }

    @Test func aTextChangedElsewhereIsShownBeforeItsStampIsTaken() {
        var changed = FixtureWorld.openPull
        changed.text = .whole(title: "Theirs", body: "Their text", stamp: "newer")
        var draft = PullTextDraft()
        draft.read(FixtureWorld.openPull)
        draft.title = "Mine"
        _ = draft.saved(.refused(code: Refusal.stateChanged))
        draft.read(changed)
        #expect(draft.title == "Mine")
        #expect(draft.start?.stamp == "stamp")
        #expect(!draft.isSavable)
        var kept = draft
        kept.keepMine()
        #expect(kept.title == "Mine")
        #expect(kept.start?.stamp == "newer")
        #expect(kept.isSavable)
        draft.useTheirs()
        #expect(draft.title == "Theirs")
        #expect(draft.body == "Their text")
        #expect(draft.start?.stamp == "newer")
    }

    @Test func aTextThatLeftThePhoneCannotBeSaved() {
        var moved = FixtureWorld.openPull
        moved.text = .onComputer
        var draft = PullTextDraft()
        draft.read(FixtureWorld.openPull)
        draft.read(moved)
        #expect(draft.notice == .closed(.onComputer))
        #expect(!draft.isSavable)
        var unread = PullTextDraft()
        #expect(unread.source == .notRead)
        unread.read(nil)
        #expect(unread.source == .unreadable)
    }

    @Test func anActionThatStaysOpenIsNeverSentASecondTime() async throws {
        let connection = FixtureConnection(answers: [.staysOpen])
        let host = try await writer(connection)
        host.keep("why?", for: Self.commented)
        #expect(await !comment(on: host))
        #expect(host.notice?.text == String(localized: .refusedOutcomeUnknown))
        #expect(await !comment(on: host))
        #expect(await connection.acted.count == 1)
    }

    @Test func anActionNoLongerListedIsCalledUnknownOnceBeforeAnotherTextIsSent() async throws {
        let connection = FixtureConnection(answers: [.answerAndReadLost])
        let host = try await writer(connection)
        host.keep("why?", for: Self.commented)
        #expect(await !comment(on: host))
        await connection.replaceActionsWithNewerOnes()
        host.keep("why? please", for: Self.commented)
        let longer = CompanionWrite.reply(thread: "t1", body: "why? please")
        func send() async -> Bool {
            await host.write(longer, on: Self.reviewed, head: Self.reviewedHead, keeping: Self.commented)
        }
        #expect(await !send())
        #expect(await connection.acted.count == 1)
        #expect(host.notice?.text == String(localized: .refusedOutcomeUnknown))
        #expect(await send())
        #expect(await connection.acted.count == 2)
    }

    @Test func aDecisionOnAnotherStateThanShownStaysOnThePhone() async throws {
        let connection = FixtureConnection()
        let host = try await host(connection)
        let approval = try #require(host.snapshot.approvals.first)
        let stale = CompanionAction.decide(
            execution: approval.execution, revision: approval.revision - 1, approve: true)
        let call = try #require(host.toolCalls.first)
        let otherArguments = CompanionAction.decideToolCall(
            callId: call.callId, argumentSha256: String(repeating: "0", count: 64), approve: true)
        for action in [stale, otherArguments] {
            #expect(await !host.perform(action, reason: .ownerApprove))
            #expect(host.notice?.text == Refusal.text(for: "companion_state_changed"))
        }
        #expect(await connection.acted.isEmpty)
    }

    @Test func everyCodeOfTheComputerHasItsOwnText() throws {
        let source = try #require(Bundle(for: BundleMark.self).url(forResource: "code", withExtension: "rs"))
        let codes = try String(contentsOf: source, encoding: .utf8)
            .matches(of: /"(companion_[a-z_]+)"/).map { String($0.1) }
        try #require(codes.count >= 15)
        #expect(Set(codes) == Set(Refusal.texts.keys.filter { $0.hasPrefix("companion_") }))
        let texts = codes.map { Refusal.text(for: $0) }
        #expect(Set(texts).count == codes.count)
        #expect(texts.allSatisfy { $0.contains(" ") && !$0.contains("companion_") })
    }

    @Test func hostTextCannotHideOrForgeAnything() {
        #expect(HostText.line("  main\u{202e}gpj.exe\u{200b}\n\u{7}rm ") == "maingpj.exe rm")
        #expect(HostText.line("a\u{3164}b") == "ab")
        #expect(HostText.arguments("{\u{202e}\u{e0041}\n}").shown == "{\\u202E\\uE0041\n}")
        #expect(HostText.arguments(String(repeating: "x", count: 4_100)).cut == 100)
        #expect(HostText.passage("a\n\u{0}b\tc") == "a\nb\tc")
        #expect(HostText.revealed("a\u{e000} \u{200d}b") == "a\\u{e000} \\u{200d}b")
        #expect(HostText.revealed("a\u{fe0f}\u{34f}") == "a\\u{fe0f}\\u{34f}")
        let emoji = "\u{2764}\u{fe0f} \u{1f469}\u{200d}\u{1f4bb} 1\u{fe0f}\u{20e3}"
        #expect(HostText.revealed(emoji) == emoji)
        #expect(HostText.passage(emoji) == emoji)
        #expect(HostText.output("\u{1b}[31mred\u{1b}[0m \u{1b}]8;;https://x\u{7}link") == "red link")
        #expect(HostText.line("**bold** [a](https://b)") == "**bold** [a](https://b)")
        #expect(HostText.line(String(repeating: "x", count: 5_000)).count == HostText.lineLimit + 1)
    }

    fileprivate static func shape(_ interface: String) -> NetworkShape {
        NetworkShape(isUsable: true, interfaces: [interface], gateways: [])
    }

    private final class MadeUpNetwork: NetworkWatch {
        private var observe: (@MainActor (NetworkShape) -> Void)?

        func start(_ observe: @escaping @MainActor (NetworkShape) -> Void) {
            self.observe = observe
        }

        func cancel() {
            observe = nil
        }

        func change(to interface: String) {
            observe?(CompanionTests.shape(interface))
        }
    }

    private func started(
        _ connection: FixtureConnection, on network: MadeUpNetwork, lossGrace: Duration
    ) -> HostModel {
        let host = HostModel(
            PreviewHost.computer, connection: connection, owner: FixtureOwner(),
            sequences: SequenceBook(FixtureSecrets()),
            files: SnapshotFiles(folder: .temporaryDirectory.appending(path: UUID().uuidString)),
            lossGrace: lossGrace, network: network)
        host.start()
        return host
    }

    @Test(.timeLimit(.minutes(1))) func onlyAChangedNetworkIsToldToTheClient() async throws {
        let connection = FixtureConnection()
        let network = MadeUpNetwork()
        let host = started(connection, on: network, lossGrace: .zero)
        network.change(to: "made-up0")
        network.change(to: "made-up0")
        network.change(to: "made-up1")
        while await connection.networkChanges == 0 { try await Task.sleep(for: .milliseconds(5)) }
        try await Task.sleep(for: .milliseconds(50))
        #expect(await connection.networkChanges == 1)
        host.stop()
    }

    @Test(.timeLimit(.minutes(1))) func aLostComputerShowsAsConnectingUntilTheGraceEnds() async throws {
        let connection = FixtureConnection(state: .unreachable)
        let host = started(connection, on: MadeUpNetwork(), lossGrace: .milliseconds(200))
        #expect(host.reachability == .connecting)
        while host.reachability != .unreachable { try await Task.sleep(for: .milliseconds(20)) }
        host.stop()
    }

    @Test(.timeLimit(.minutes(1))) func aFlappingNetworkDoesNotHideALostComputer() async throws {
        let network = MadeUpNetwork()
        let connection = FixtureConnection(state: .unreachable)
        let host = started(connection, on: network, lossGrace: .milliseconds(200))
        var turn = 0
        while host.reachability != .unreachable {
            turn += 1
            network.change(to: "made-up\(turn % 2)")
            try await Task.sleep(for: .milliseconds(20))
        }
        host.stop()
    }

    private static let fileReference = ReviewFileReference(
        review: ReviewReference(repository: "a", number: 412), head: "8c41f0be2277",
        files: FixtureWorld.listedFiles, index: 0)

    @Test func aFileIsReadInPartsAndItsCommentStandsAtItsLine() async throws {
        let connection = FixtureConnection()
        let model = FileDiffModel(Self.fileReference)
        await model.load(over: connection)
        let first = try #require(model.file)
        let row = try #require(DiffComments(first).atRow.keys.first)
        #expect(first.lines[row].newLine == 89)
        await model.loadMore(over: connection)
        let whole = try #require(model.file)
        #expect(whole.lines.count > first.lines.count && whole.next == nil)
        model.step(1)
        #expect(model.file == nil && model.hasPrevious && model.hasNext)
    }

    @Test func anOlderComputerIsAskedToBeUpdated() async {
        let model = FileDiffModel(Self.fileReference)
        await model.load(over: FixtureConnection(fileRefusal: Refusal.malformedRequest))
        #expect(model.problem == String(localized: .diffUpdateComputer))
        #expect(model.file == nil && !model.isLoading)
    }

    @Test func askingForMoreTwiceAddsOnePageAndALateAnswerIsDropped() async {
        let reading = Reading<[Int]>()
        await reading.load { [1] }
        await reading.extend { held in
            await reading.extend { $0 + [2] }
            return held + [2]
        }
        #expect(reading.value == [1, 2])

        await reading.load {
            await reading.load { [4] }
            return [3]
        }
        #expect(reading.value == [4])
    }
}
