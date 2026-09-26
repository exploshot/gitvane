const BIDI_CONTROL_PATTERN = /[؜‎‏‪-‮⁦-⁩]/g
const UNICODE_ESCAPE_RADIX = 16
const UNICODE_ESCAPE_DIGITS = 4

function unicodeEscape(character: string): string {
  const hex = character.charCodeAt(0).toString(UNICODE_ESCAPE_RADIX).toUpperCase()
  return `\\u${hex.padStart(UNICODE_ESCAPE_DIGITS, '0')}`
}

export function visibleRepositoryText(value: string): string {
  return value.replace(BIDI_CONTROL_PATTERN, unicodeEscape)
}
