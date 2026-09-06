import { computed, ref } from 'vue'
import type { Ref } from 'vue'

function pathScore(path: string, query: string): number | null {
  const value = path.toLowerCase()
  const basename = value.slice(value.lastIndexOf('/') + 1)
  if (basename === query) return 0
  if (basename.startsWith(query)) return 1
  if (basename.includes(query)) return 2
  if (value.includes(query)) return 3
  let cursor = 0
  for (const character of query) {
    const index = value.indexOf(character, cursor)
    if (index < 0) return null
    cursor = index + 1
  }
  return 4
}

export function fuzzyFileSearch<T>(items: readonly T[], query: string, paths: (item: T) => readonly string[]): T[] {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean)
  if (terms.length === 0) return [...items]
  return items.flatMap((item, index) => {
    const names = paths(item)
    let score = 0
    for (const term of terms) {
      const matches = names.map(path => pathScore(path, term)).filter((value): value is number => value !== null)
      if (matches.length === 0) return []
      score += Math.min(...matches)
    }
    return [{ item, score, index }]
  }).sort((left, right) => left.score - right.score || left.index - right.index).map(match => match.item)
}

export function useFuzzyFileSearch<T>(items: Readonly<Ref<readonly T[]>>, paths: (item: T) => readonly string[]) {
  const query = ref('')
  const filtered = computed(() => fuzzyFileSearch(items.value, query.value, paths))
  return { query, filtered }
}
