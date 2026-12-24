import Foundation

enum Delivery: Equatable {
    case delivered
    case refused(code: String)
    case unsettled
    case notSent

    static func refusing(_ code: String) -> Delivery {
        switch code {
        case Refusal.outcomeUnknown, Refusal.repositoryOutcomeUnknown: .unsettled
        default: .refused(code: code)
        }
    }
}

struct PullTextDraft: Equatable {
    struct Version: Equatable {
        let head: String
        let stamp: String
        let title: String
        let body: String
    }

    enum Closed: Equatable {
        case onComputer
        case oldComputer
    }

    enum Source: Equatable {
        case notRead
        case unreadable
        case closed(Closed)
        case open(Version)
    }

    enum Notice: Equatable {
        case moved
        case unsettled
        case closed(Closed)
        case theirs(Version)
    }

    var title = ""
    var body = ""
    private(set) var source = Source.notRead
    private(set) var notice: Notice?

    var start: Version? {
        if case .open(let version) = source { version } else { nil }
    }

    var isSavable: Bool {
        switch notice {
        case .closed, .theirs: false
        case .moved, .unsettled, nil: start != nil
        }
    }

    mutating func read(_ pull: CompanionPullRequest?) {
        guard let pull else {
            if start == nil { source = .unreadable }
            return
        }
        switch pull.text {
        case .whole(let title, let body, let stamp):
            take(Version(head: pull.head, stamp: stamp, title: title, body: body))
        case .onComputer:
            close(.onComputer)
        case nil:
            close(.oldComputer)
        }
    }

    mutating func keepMine() {
        guard case .theirs(let version) = notice else { return }
        source = .open(version)
        notice = nil
    }

    mutating func useTheirs() {
        guard case .theirs(let version) = notice else { return }
        show(version)
    }

    mutating func saved(_ delivery: Delivery) -> Bool {
        switch delivery {
        case .delivered: return true
        case .refused(code: Refusal.stateChanged): notice = .moved
        case .unsettled: notice = .unsettled
        case .refused, .notSent: break
        }
        return false
    }

    private mutating func take(_ version: Version) {
        guard let held = start else {
            show(version)
            return
        }
        let isMine =
            version.title == ActionText.trimmed(title) && version.body == ActionText.trimmed(body)
        if held.stamp == version.stamp || isMine {
            source = .open(version)
            notice = nil
        } else {
            notice = .theirs(version)
        }
    }

    private mutating func show(_ version: Version) {
        title = version.title
        body = version.body
        source = .open(version)
        notice = nil
    }

    private mutating func close(_ reason: Closed) {
        if start == nil {
            source = .closed(reason)
        } else {
            notice = .closed(reason)
        }
    }
}
