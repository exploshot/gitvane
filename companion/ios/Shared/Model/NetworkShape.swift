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

@MainActor
protocol NetworkWatch {
    func start(_ observe: @escaping @MainActor (NetworkShape) -> Void)
    func cancel()
}

@MainActor
final class PathWatch: NetworkWatch {
    private let monitor = NWPathMonitor()

    func start(_ observe: @escaping @MainActor (NetworkShape) -> Void) {
        monitor.pathUpdateHandler = { path in
            let shape = NetworkShape(path)
            MainActor.assumeIsolated { observe(shape) }
        }
        monitor.start(queue: .main)
    }

    func cancel() {
        monitor.cancel()
    }
}
