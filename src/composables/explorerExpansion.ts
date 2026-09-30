import { EXPLORER_EXPANSION_MAX_KEY_BYTES, EXPLORER_EXPANSION_MAX_KEYS } from '@/constants/explorer'

export function isExplorerExpansionKey(value: string): boolean {
  return value.length > 0 && new TextEncoder().encode(value).length <= EXPLORER_EXPANSION_MAX_KEY_BYTES
}

export function normalizeExplorerExpansions(value: unknown): Record<string, boolean> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return {}
  const result = Object.create(null) as Record<string, boolean>
  let count = 0
  for (const [key, expanded] of Object.entries(value)) {
    if (!isExplorerExpansionKey(key) || typeof expanded !== 'boolean') continue
    if (count >= EXPLORER_EXPANSION_MAX_KEYS) break
    result[key] = expanded
    count += 1
  }
  return result
}

export function isExplorerExpansionMap(value: unknown): boolean {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return false
  const entries = Object.entries(value)
  return entries.length <= EXPLORER_EXPANSION_MAX_KEYS
    && entries.every(([key, expanded]) => isExplorerExpansionKey(key) && typeof expanded === 'boolean')
}
