const BIDI_CONTROL_PATTERN = /[؜‎‏‪-‮⁦-⁩]/g
const C0_CONTROL_MAX = 0x1f
const DELETE_CHARACTER = 0x7f
const C1_CONTROL_MIN = 0x80
const C1_CONTROL_MAX = 0x9f
const UNICODE_ESCAPE_RADIX = 16
const UNICODE_ESCAPE_DIGITS = 4

function unicodeEscape(character: string): string {
  const hex = character.charCodeAt(0).toString(UNICODE_ESCAPE_RADIX).toUpperCase()
  return `\\u${hex.padStart(UNICODE_ESCAPE_DIGITS, '0')}`
}

export function visibleRepositoryText(value: string): string {
  return value.replace(BIDI_CONTROL_PATTERN, unicodeEscape)
}

function visibleTextControl(character: string): string {
  const codePoint = character.charCodeAt(0)
  if (codePoint > C0_CONTROL_MAX && codePoint !== DELETE_CHARACTER
    && (codePoint < C1_CONTROL_MIN || codePoint > C1_CONTROL_MAX)) return character
  if (character === '\n') return '\\n'
  if (character === '\r') return '\\r'
  if (character === '\t') return '\\t'
  return unicodeEscape(character)
}

export function visibleRecoveryText(value: string): string {
  return visibleRepositoryText(Array.from(value, visibleTextControl).join(''))
}
