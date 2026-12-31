import SwiftUI

struct HostLine: View {
    let text: String

    init(_ text: String) {
        self.text = HostText.line(text)
    }

    var body: some View {
        Text(verbatim: text)
    }
}

struct Pill: View {
    let text: LocalizedStringResource
    let tone: Color

    var body: some View {
        Text(text)
            .font(.caption.weight(.medium))
            .foregroundStyle(tone)
            .padding(.horizontal, Spacing.medium)
            .padding(.vertical, Spacing.hairline)
            .background(tone.opacity(0.12), in: .capsule)
            .fixedSize(horizontal: false, vertical: true)
    }
}

struct Fact: View {
    let label: LocalizedStringResource
    let value: String
    var isCode = false
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        LabeledContent {
            Text(verbatim: value)
                .font(isCode ? .callout.monospaced() : .callout)
                .foregroundStyle(Palette.text)
                .multilineTextAlignment(typeSize.isAccessibilitySize ? .leading : .trailing)
                .typesettingLanguage(isCode ? .code : .automatic)
        } label: {
            Text(label).font(.callout).foregroundStyle(Palette.muted)
        }
        .accessibilityElement(children: .combine)
    }
}

struct Ago: View {
    let date: Date

    var body: some View {
        Text(date, format: .relative(presentation: .named))
            .font(.caption)
            .foregroundStyle(Palette.muted)
    }
}

struct EntryRow<Status: View>: View {
    let context: String
    let date: Date?
    let title: String
    var detail: String?
    @ViewBuilder let status: Status
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let isLarge = typeSize.isAccessibilitySize
        let line = isLarge
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: Spacing.small))
            : AnyLayout(HStackLayout(spacing: Spacing.medium))
        VStack(alignment: .leading, spacing: Spacing.small) {
            line {
                Text(verbatim: context)
                    .font(.caption)
                    .foregroundStyle(Palette.muted)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if !isLarge { Spacer(minLength: 0) }
                if let date { Ago(date: date).layoutPriority(1) }
            }
            Text(verbatim: title).font(.body.weight(.medium)).lineLimit(2)
            if let detail {
                Text(verbatim: detail).font(.callout).foregroundStyle(Palette.muted).lineLimit(1)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Spacing.medium) { status }
                VStack(alignment: .leading, spacing: Spacing.small) { status }
            }
        }
        .padding(.vertical, Spacing.small)
        .accessibilityElement(children: .combine)
    }
}

struct EmptyNote: View {
    let title: LocalizedStringResource
    let symbol: String
    let detail: LocalizedStringResource

    var body: some View {
        ContentUnavailableView {
            Label { Text(title) } icon: { Image(systemName: symbol) }
        } description: {
            Text(detail)
        }
    }
}

struct WideButton: View {
    enum Role {
        case primary
        case secondary
        case dangerous
    }

    let title: LocalizedStringResource
    let role: Role
    var isBusy = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            ZStack {
                Text(title).fontWeight(.semibold).multilineTextAlignment(.center).opacity(isBusy ? 0 : 1)
                if isBusy { ProgressView() }
            }
            .frame(maxWidth: .infinity, minHeight: Spacing.touch)
            .padding(.horizontal, Spacing.medium)
            .foregroundStyle(foreground)
            .background(background, in: .rect(cornerRadius: Spacing.radius))
            .overlay {
                if role != .primary {
                    RoundedRectangle(cornerRadius: Spacing.radius).stroke(Palette.border)
                }
            }
        }
        .buttonStyle(.plain)
        .modifier(DimmedWhenDisabled())
    }

    private var foreground: Color {
        switch role {
        case .primary: Palette.onAccent
        case .secondary: Palette.text
        case .dangerous: Palette.danger
        }
    }

    private var background: Color {
        role == .primary ? Palette.accent : Palette.surface
    }
}

private struct DimmedWhenDisabled: ViewModifier {
    @Environment(\.isEnabled) private var isEnabled

    func body(content: Content) -> some View {
        content.opacity(isEnabled ? 1 : 0.45)
    }
}

struct ActionBar<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        ViewThatFits(in: .horizontal) {
            EqualRow(spacing: Spacing.large) { content }
            VStack(spacing: Spacing.medium) { content }
        }
        .padding(.horizontal, Spacing.page)
        .padding(.vertical, Spacing.medium)
        .background(.bar)
    }
}

private struct EqualRow: Layout {
    let spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout Void) -> CGSize {
        let count = CGFloat(subviews.count)
        let widest = subviews.map { $0.sizeThatFits(.unspecified).width }.reduce(0, max)
        let width = proposal.width.flatMap { $0.isFinite ? $0 : nil }
            ?? widest * count + spacing * max(count - 1, 0)
        let share = share(of: width, among: subviews)
        let height = subviews.map { $0.sizeThatFits(share).height }.reduce(0, max)
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout Void) {
        let share = share(of: bounds.width, among: subviews)
        var x = bounds.minX
        for subview in subviews {
            subview.place(at: CGPoint(x: x, y: bounds.midY), anchor: .leading, proposal: share)
            x += (share.width ?? 0) + spacing
        }
    }

    private func share(of width: CGFloat, among subviews: Subviews) -> ProposedViewSize {
        let count = CGFloat(max(subviews.count, 1))
        return ProposedViewSize(width: (width - spacing * (count - 1)) / count, height: nil)
    }
}

extension TypesettingLanguage {
    static let code = explicit(Locale.Language(identifier: "zxx"))
}

extension View {
    func page() -> some View {
        listStyle(.insetGrouped)
            .scrollContentBackground(.hidden)
            .background(Palette.background)
    }

    func surfaceRow() -> some View {
        listRowBackground(Palette.surface)
            .listRowSeparatorTint(Palette.border)
    }
}
