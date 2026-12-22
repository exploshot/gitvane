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
    ])
    func pairingAddressRefusesTheRest(link: String, reason: PairingRejection) {
        #expect(throws: reason) { try PairingAddress(link) }
    }

    @Test func sequenceNumbersRiseEvenWhenTheClockGoesBack() {
        var ledger = SequenceLedger()
        let now = Date(timeIntervalSince1970: 1_000)
        #expect(ledger.next(at: now) == 1_000_000)
        #expect(ledger.next(at: now.addingTimeInterval(-500)) == 1_000_001)
        ledger.giveBack(1_000_000)
        #expect(ledger.next(at: now) == 1_000_002)
        ledger.giveBack(1_000_002)
        #expect(ledger.next(at: now.addingTimeInterval(9)) == 1_000_002)
        #expect(ledger.next(at: now) == 1_000_003)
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

    @Test func aDecisionOnAnOlderStateStaysOnThePhone() async throws {
        let connection = FixtureConnection()
        let host = try await host(connection)
        let approval = try #require(host.snapshot.approvals.first)
        let stale = CompanionAction.decide(
            execution: approval.execution, revision: approval.revision - 1, approve: true)
        #expect(await !host.perform(stale, reason: .ownerApprove))
        #expect(await connection.acted.isEmpty)
        #expect(host.notice?.text == Refusal.text(for: "companion_state_changed"))
    }

    @Test func everyCodeOfTheComputerHasItsOwnText() throws {
        let source = try #require(Bundle(for: BundleMark.self).url(forResource: "code", withExtension: "rs"))
        let codes = try String(contentsOf: source, encoding: .utf8)
            .matches(of: /"(companion_[a-z_]+)"/).map { String($0.1) }
        try #require(codes.count >= 15)
        #expect(Set(codes) == Set(Refusal.texts.keys))
        let texts = codes.map { Refusal.text(for: $0) }
        #expect(Set(texts).count == codes.count)
        #expect(texts.allSatisfy { $0.contains(" ") && !$0.contains("companion_") })
    }

    @Test func theKeychainKeepsThePhoneKeyAcrossStarts() throws {
        let first = try PhoneIdentity(Keychain())
        #expect(try PhoneIdentity(Keychain()).key == first.key)
        #expect(first.key.count == 32)
        let book = SequenceBook(Keychain())
        let sequence = try book.take()
        #expect(try SequenceBook(Keychain()).take() > sequence)
    }

    @Test func hostTextCannotHideOrForgeAnything() {
        #expect(HostText.line("  main\u{202e}gpj.exe\u{200b}\n\u{7}rm ") == "maingpj.exerm")
        #expect(HostText.passage("a\n\u{0}b\tc") == "a\nb\tc")
        #expect(HostText.output("\u{1b}[31mred\u{1b}[0m \u{1b}]8;;https://x\u{7}link") == "red link")
        #expect(HostText.line("**bold** [a](https://b)") == "**bold** [a](https://b)")
        #expect(HostText.line(String(repeating: "x", count: 5_000)).count == HostText.lineLimit + 1)
    }
}
