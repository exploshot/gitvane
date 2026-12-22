import SwiftUI

enum Palette {
    static let background = tone(light: 0xF5F6F8, dark: 0x0B0D12)
    static let surface = tone(light: 0xFFFFFF, dark: 0x1A1D26)
    static let sunken = tone(light: 0xF3F4F6, dark: 0x08090D)
    static let border = tone(light: 0xD6D9E0, dark: 0x232733)
    static let text = tone(light: 0x20232B, dark: 0xE6E8EE)
    static let muted = tone(light: 0x555D6B, dark: 0x98A1B1)
    static let accent = tone(light: 0x6554D9, dark: 0xA99AFF)
    static let onAccent = tone(light: 0xFFFFFF, dark: 0x0B0D12)
    static let success = tone(light: 0x1A7030, dark: 0x3FB950)
    static let danger = tone(light: 0xB3261E, dark: 0xF85149)
    static let warning = tone(light: 0x7D5600, dark: 0xD6A032)
    static let info = tone(light: 0x2367C9, dark: 0x4C8DFF)

    private static func tone(light: UInt32, dark: UInt32) -> Color {
        Color(UIColor { $0.userInterfaceStyle == .dark ? color(dark) : color(light) })
    }

    private static func color(_ value: UInt32) -> UIColor {
        UIColor(
            red: CGFloat(value >> 16 & 0xFF) / 255, green: CGFloat(value >> 8 & 0xFF) / 255,
            blue: CGFloat(value & 0xFF) / 255, alpha: 1)
    }
}

enum Spacing {
    static let hairline: CGFloat = 2
    static let small: CGFloat = 4
    static let medium: CGFloat = 8
    static let large: CGFloat = 12
    static let page: CGFloat = 16
    static let radius: CGFloat = if #available(iOS 26, *) { 22 } else { 10 }
    static let touch: CGFloat = 44
}
