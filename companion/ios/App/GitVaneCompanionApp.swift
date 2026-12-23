import SwiftUI

@main
struct GitVaneCompanionApp: App {
    @State private var app = AppModel(
        secrets: Keychain(), files: .standard, owner: DeviceOwnerCheck(),
        open: { try CompanionClient(phoneKey: $0, address: $1) })

    var body: some Scene {
        WindowGroup { RootView(app: app) }
    }
}
