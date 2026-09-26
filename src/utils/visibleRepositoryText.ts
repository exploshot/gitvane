const BIDI_CONTROL_PATTERN = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g

export function visibleRepositoryText(value: string): string {
  return value.replace(BIDI_CONTROL_PATTERN, character => `\\u${character.charCodeAt(0).toString(16).toUpperCase()}`)
}
