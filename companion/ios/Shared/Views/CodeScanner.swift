import AVFoundation
import SwiftUI
import VisionKit

struct CodeScanner: View {
    let found: (String) -> Void
    @State private var access = AVCaptureDevice.authorizationStatus(for: .video)
    @State private var hasFailed = false
    @Environment(\.openURL) private var openURL

    var body: some View {
        Group {
            if !DataScannerViewController.isSupported || hasFailed {
                note(.cameraMissing, .cameraMissingDetail)
            } else if access == .denied || access == .restricted {
                note(.cameraDenied, .cameraDeniedDetail)
            } else if access == .authorized {
                LiveScanner(found: found) { hasFailed = true }
                    .accessibilityLabel(Text(.scannerLabel))
            } else {
                ProgressView()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Palette.sunken)
        .task {
            guard access == .notDetermined else { return }
            _ = await AVCaptureDevice.requestAccess(for: .video)
            access = AVCaptureDevice.authorizationStatus(for: .video)
        }
    }

    private func note(_ title: LocalizedStringResource, _ detail: LocalizedStringResource) -> some View {
        ContentUnavailableView {
            Label { Text(title) } icon: { Image(systemName: "camera") }
        } description: {
            Text(detail)
        } actions: {
            if access == .denied, let settings = URL(string: UIApplication.openSettingsURLString) {
                Button { openURL(settings) } label: { Text(.openSettings) }
            }
        }
    }
}

private struct LiveScanner: UIViewControllerRepresentable {
    let found: (String) -> Void
    let failed: () -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])], qualityLevel: .balanced,
            isHighFrameRateTrackingEnabled: false, isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {
        guard !scanner.isScanning else { return }
        do { try scanner.startScanning() } catch { Task { failed() } }
    }

    static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Coordinator) {
        scanner.stopScanning()
    }

    func makeCoordinator() -> Coordinator { Coordinator(found: found) }

    @MainActor
    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        private let found: (String) -> Void

        init(found: @escaping (String) -> Void) {
            self.found = found
        }

        func dataScanner(
            _ dataScanner: DataScannerViewController, didAdd addedItems: [RecognizedItem],
            allItems: [RecognizedItem]
        ) {
            for case .barcode(let code) in addedItems {
                if let text = code.payloadStringValue { found(text) }
            }
        }
    }
}
