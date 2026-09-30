import {
  EXPLORER_EXPANSION_MAX_KEY_BYTES,
  EXPLORER_EXPANSION_MAX_KEYS,
  EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES,
} from '@/constants/explorer'

const encoder = new TextEncoder()

function serializedBytes(value: Record<string, boolean>): number {
  return encoder.encode(JSON.stringify(value)).length
}

export function isExplorerExpansionKey(value: string): boolean {
  return value.length > 0 && new TextEncoder().encode(value).length <= EXPLORER_EXPANSION_MAX_KEY_BYTES
}

export function normalizeExplorerExpansions(value: unknown): Record<string, boolean> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return {}
  const result = Object.create(null) as Record<string, boolean>
  for (const [key, expanded] of Object.entries(value)) {
    if (!isExplorerExpansionKey(key) || typeof expanded !== 'boolean') continue
    result[key] = expanded
  }
  while (Object.keys(result).length > EXPLORER_EXPANSION_MAX_KEYS
    || serializedBytes(result) > EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES) {
    const oldestCollapsed = Object.entries(result).find(([, expanded]) => !expanded)
    const oldest = oldestCollapsed ?? Object.entries(result)[0]
    if (oldest === undefined) break
    delete result[oldest[0]]
  }
  return result
}

export function isExplorerExpansionMapShape(value: unknown): value is Record<string, boolean> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return false
  const entries = Object.entries(value)
  return entries.length <= EXPLORER_EXPANSION_MAX_KEYS
    && entries.every(([key, expanded]) => isExplorerExpansionKey(key) && typeof expanded === 'boolean')
}

export function isExplorerExpansionMap(value: unknown): boolean {
  return isExplorerExpansionMapShape(value)
    && serializedBytes(value as Record<string, boolean>) <= EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES
}
