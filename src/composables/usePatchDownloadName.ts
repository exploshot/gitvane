import { REVIEW_DIFF_FALLBACK_PATCH_NAME } from '@/constants/reviewDiff'

const CONTROL_CODE_POINT_MAX = 0x1f
const DELETE_CODE_POINT = 0x7f
const RESERVED_BASENAMES = new Set(['', '.', '..'])

function isControlCodePoint(codePoint: number): boolean {
  return codePoint <= CONTROL_CODE_POINT_MAX || codePoint === DELETE_CODE_POINT
}

function stripControlCharacters(value: string): string {
  return Array.from(value)
    .filter((character) => {
      const codePoint = character.codePointAt(0)
      return codePoint === undefined || !isControlCodePoint(codePoint)
    })
    .join('')
}

export function patchDownloadFileName(path: string): string {
  const segments = path.split(/[\\/]+/)
  const base = stripControlCharacters(segments[segments.length - 1] ?? '').trim()
  if (RESERVED_BASENAMES.has(base)) return REVIEW_DIFF_FALLBACK_PATCH_NAME
  return `${base}.patch`
}
