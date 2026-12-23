import SwiftUI

struct MarkdownText: View {
    private let source: String
    @State private var parsed: (source: String, blocks: [MarkdownBlock])?
    @State private var asked: URL?
    @Environment(\.openURL) private var openURL

    init(_ source: String) {
        self.source = source
    }

    var body: some View {
        Group {
            if let parsed, parsed.source == source {
                MarkdownBlocks(blocks: parsed.blocks)
            } else {
                Text(verbatim: HostText.passage(source))
            }
        }
        .font(.callout)
        .tint(Palette.accent)
        .frame(maxWidth: .infinity, alignment: .leading)
        .environment(\.openURL, OpenURLAction { url in
            asked = MarkdownDocument.link(url)
            return .handled
        })
        .alert(Text(.markdownOpenLink), isPresented: isAsking, presenting: asked) { url in
            Button { openURL(url) } label: { Text(.markdownOpen) }
            Button(role: .cancel) {} label: { Text(.cancel) }
        } message: { url in
            Text(verbatim: [url.host(), url.absoluteString].compactMap { $0 }.joined(separator: "\n\n"))
        }
        .task(id: source) {
            let text = source
            let blocks = await Task.detached { MarkdownDocument.blocks(text) }.value
            parsed = (text, blocks)
        }
    }

    private var isAsking: Binding<Bool> {
        Binding(get: { asked != nil }, set: { if !$0 { asked = nil } })
    }
}
