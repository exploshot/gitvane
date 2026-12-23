import Network

struct NetworkShape: Equatable, Sendable {
    let isUsable: Bool
    let interfaces: [String]
    let gateways: [String]
}

extension NetworkShape {
    init(_ path: NWPath) {
        self.init(
            isUsable: path.status == .satisfied,
            interfaces: path.availableInterfaces.map(\.name),
            gateways: path.gateways.map { "\($0)" })
    }
}
