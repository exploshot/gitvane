import SwiftUI

struct DiffRow: View {
    let line: CompanionDiffLine
    let digits: Int
    let characterWidth: CGFloat
    let wraps: Bool

    private static let tab = "    "
    private static let markerColumns = 2

    static func shown(_ text: String) -> String {
        HostText.output(Substring(text)).replacingOccurrences(of: "\t", with: tab)
    }

    static func digits(_ file: CompanionFileDiff) -> Int {
        let highest = file.lines.reduce(0) { max($0, $1.oldLine ?? 0, $1.newLine ?? 0) }
        return String(highest).count
    }

    static func gutterColumns(_ file: CompanionFileDiff) -> Int {
        2 * (digits(file) + 1) + markerColumns
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 0) {
            if line.kind != .hunk {
                number(line.oldLine)
                number(line.newLine)
                Text(verbatim: marker)
                    .frame(width: CGFloat(Self.markerColumns) * characterWidth)
                    .accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: Self.shown(line.text))
                    .foregroundStyle(line.kind == .hunk ? Palette.muted : Palette.text)
                    .fixedSize(horizontal: !wraps, vertical: true)
                if line.cut {
                    Label { Text(.diffLineCut) } icon: { Image(systemName: "scissors") }
                        .foregroundStyle(Palette.warning)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(.caption.monospaced())
        .typesettingLanguage(.code)
        .padding(.horizontal, Spacing.medium)
        .padding(.vertical, line.kind == .hunk ? Spacing.medium : 1)
        .background(background)
        .accessibilityElement(children: .combine)
        .accessibilityValue(spokenKind.map { Text($0) } ?? Text(verbatim: ""))
    }

    private func number(_ value: UInt32?) -> some View {
        Text(verbatim: value.map { String($0) } ?? "")
            .foregroundStyle(Palette.muted)
            .frame(width: CGFloat(digits + 1) * characterWidth, alignment: .trailing)
    }

    private var marker: String {
        switch line.kind {
        case .addition: "+"
        case .deletion: "−"
        case .context, .hunk: ""
        }
    }

    private var spokenKind: LocalizedStringResource? {
        switch line.kind {
        case .addition: .fileAdded
        case .deletion: .fileDeleted
        case .context, .hunk: nil
        }
    }

    private var background: Color {
        switch line.kind {
        case .addition: Palette.success.opacity(0.14)
        case .deletion: Palette.danger.opacity(0.14)
        case .hunk: Palette.sunken
        case .context: .clear
        }
    }
}
