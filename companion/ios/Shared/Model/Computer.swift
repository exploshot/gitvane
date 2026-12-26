import Foundation

struct Computer: Codable, Hashable, Identifiable {
    private(set) var address: ComputerAddress
    var name: String
    let pairedAt: Date
    var capabilities: Set<CompanionCapability>
    var rightsAsOf: Date?
    var version: UInt32?
    var revoked = false
    var ownRelay: String?

    var id: String { address.node }

    init(address: ComputerAddress, paired: PairedComputer) {
        self.address = address
        name = HostText.line(paired.host)
        pairedAt = .now
        capabilities = Set(paired.capabilities)
    }

    var dialAddress: ComputerAddress {
        var dialled = address
        dialled.relay = address.relay.flatMap { RelayAddress.isSecure($0) ? $0 : nil }
        dialled.ownRelay = ownRelay
        return dialled
    }

    mutating func move(to device: CompanionDeviceInfo) {
        if let relay = device.relay { address.relay = relay }
        if !device.addresses.isEmpty { address.addresses = device.addresses }
        version = device.version
        let granted = Set(device.capabilities)
        if granted != capabilities { (capabilities, rightsAsOf) = (granted, .now) }
    }
}

struct Right: Equatable {
    let capability: CompanionCapability
    let allowed: Bool
    let asOf: Date

    init(_ capability: CompanionCapability, allowed: Bool) {
        self.capability = capability
        self.allowed = allowed
        asOf = .now
    }

    init(_ capability: CompanionCapability, of computer: Computer, after actions: [CompanionActionRecord]) {
        self.capability = capability
        let last = actions.filter { $0.capability == capability }.max { $0.sequence < $1.sequence }
        let granted = computer.rightsAsOf ?? computer.pairedAt
        if let last, last.at > granted {
            allowed = last.outcome != .failed(code: Refusal.capabilityMissing)
            asOf = last.at
        } else {
            allowed = computer.capabilities.contains(capability)
            asOf = granted
        }
    }
}

extension CompanionCapability: CaseIterable {
    public static var allCases: [Self] { companionCapabilities() }
}

extension CompanionActionRecord {
    var at: Date { Date(milliseconds: atMs) }
}

extension Date {
    init(milliseconds: Int64) {
        self.init(timeIntervalSince1970: Double(milliseconds) / 1_000)
    }
}
