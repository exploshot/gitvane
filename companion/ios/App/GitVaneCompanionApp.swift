import SwiftUI

@main
struct GitVaneCompanionApp: App {
    @State private var app = AppModel(
        secrets: Keychain(), files: .standard, owner: DeviceOwnerCheck(), open: nil)

    var body: some Scene {
        WindowGroup { RootView(app: app) }
    }
}
