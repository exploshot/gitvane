function rawOffset(text: string, normalizedOffset: number): number {
  let raw = 0
  let normalized = 0
  while (normalized < normalizedOffset && raw < text.length) {
    if (text[raw] === '\r' && text[raw + 1] === '\n') raw += 1
    raw += 1
    normalized += 1
  }
  return raw
}

export function applyTextareaEdit(previous: string, next: string): string {
  const normalized = previous.replace(/\r\n?/g, '\n')
  if (normalized === next) return previous
  let start = 0
  while (start < normalized.length && start < next.length && normalized[start] === next[start]) start += 1
  let beforeEnd = normalized.length
  let afterEnd = next.length
  while (beforeEnd > start && afterEnd > start && normalized[beforeEnd - 1] === next[afterEnd - 1]) {
    beforeEnd -= 1
    afterEnd -= 1
  }
  const ending = previous.match(/\r\n|\r|\n/)?.[0] ?? '\n'
  const inserted = next.slice(start, afterEnd).replace(/\n/g, ending)
  return previous.slice(0, rawOffset(previous, start)) + inserted + previous.slice(rawOffset(previous, beforeEnd))
}
