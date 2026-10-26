import type { WorkspaceReview } from '@/types/generated/bindings'

export type ImageReadSource = { kind: 'local'; repoPath: string }
  | { kind: 'review'; review: WorkspaceReview; baseOid: string; headOid: string }

export const IMAGE_PREVIEW_MAX_BYTES = 4 * 1024 * 1024
export const IMAGE_BASE_UNAVAILABLE = ''
export const IMAGE_SWIPE_START_PERCENT = 50
export const IMAGE_SWIPE_MIN_PERCENT = 0
export const IMAGE_SWIPE_MAX_PERCENT = 100
export const IMAGE_BASE64_CHUNK_BYTES = 3 * 8192

export const IMAGE_MIME_TYPES = new Set([
  'image/png', 'image/jpeg', 'image/gif', 'image/webp',
  'image/bmp', 'image/x-icon', 'image/svg+xml',
])

export const IMAGE_EXTENSIONS = new Set(['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'ico', 'svg'])
export const IMAGE_MIME_BY_EXTENSION: Readonly<Record<string, string>> = {
  png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif',
  webp: 'image/webp', bmp: 'image/bmp', ico: 'image/x-icon', svg: 'image/svg+xml',
}

const RAW_PATH_PREFIX = 'git-raw-path:'
const RAW_PATH_HEX = /^[0-9a-f]+$/
const DOT_BYTE = '.'.charCodeAt(0)
const SLASH_BYTE = '/'.charCodeAt(0)
const IMAGE_EXTENSION_MAX_LENGTH = Math.max(...Array.from(IMAGE_EXTENSIONS, extension => extension.length))

function imageExtension(path: string | null | undefined): string | null {
  if (path == null) return null
  if (path.startsWith(RAW_PATH_PREFIX)) {
    const hex = path.slice(RAW_PATH_PREFIX.length)
    if (hex.length === 0 || hex.length % 2 !== 0 || !RAW_PATH_HEX.test(hex)) return null
    let extension = ''
    for (let index = hex.length - 2; index >= 0; index -= 2) {
      const byte = Number.parseInt(hex.slice(index, index + 2), 16)
      if (byte === SLASH_BYTE) return null
      if (byte === DOT_BYTE) return extension.toLowerCase()
      if (extension.length >= IMAGE_EXTENSION_MAX_LENGTH) return null
      extension = String.fromCharCode(byte) + extension
    }
    return null
  }
  const dot = path.lastIndexOf('.')
  if (dot <= path.lastIndexOf('/')) return null
  return path.slice(dot + 1).toLowerCase()
}

export function isImagePath(path: string | null | undefined): boolean {
  const extension = imageExtension(path)
  return extension !== null && IMAGE_EXTENSIONS.has(extension)
}

export function imageMimeForPath(path: string | null | undefined): string | null {
  const extension = imageExtension(path)
  return extension === null ? null : IMAGE_MIME_BY_EXTENSION[extension] ?? null
}

export function isPreviewableImageDiff(file: { binary: boolean; oldPath: string | null; newPath: string | null;
  hunks: readonly unknown[] }): boolean {
  const image = isImagePath(file.newPath) || isImagePath(file.oldPath)
  const svg = imageMimeForPath(file.newPath) === 'image/svg+xml' || imageMimeForPath(file.oldPath) === 'image/svg+xml'
  return image && (file.binary || file.hunks.length === 0 || svg)
}

function formattedBytes(size: number): string {
  return `${new Intl.NumberFormat().format(size)} B`
}

const IMAGE_MISSING_VALUE = '—'

export const IMAGE_DIFF_COPY = {
  before: 'Before', after: 'After', swipe: 'Reveal after image',
  loading: 'Loading image preview…', tooLarge: 'Too large to preview',
  unavailable: 'Image preview unavailable', unsupported: 'Unsupported image content',
  stale: 'Image changed since this diff was computed', refresh: 'Refresh image diff',
  missingValue: IMAGE_MISSING_VALUE,
  dimensions: (width: number, height: number): string => `${width} × ${height} px`,
  bytes: formattedBytes,
  sizeChange: (size: number): string => `Size Δ ${size >= 0 ? '+' : '−'}${new Intl.NumberFormat().format(Math.abs(size))} B`,
  dimensionChange: (width: number, height: number): string => `Dimensions Δ ${width >= 0 ? '+' : '−'}${Math.abs(width)} × ${height >= 0 ? '+' : '−'}${Math.abs(height)} px`,
  binarySizes: (before: number | null, after: number | null): string => `${before === null ? IMAGE_MISSING_VALUE : formattedBytes(before)} → ${after === null ? IMAGE_MISSING_VALUE : formattedBytes(after)}`,
} as const
