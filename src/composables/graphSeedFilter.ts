import { shallowRef } from 'vue'

import { GRAPH_SEED_FILTER } from '@/constants/graphSeedFilter'
import type { GraphSeedFilter, WorktreeViewState } from '@/types/generated/bindings'

const filters = shallowRef(new Map<string, GraphSeedFilter>())

export function graphSeedFilterFor(path: string | null): GraphSeedFilter | null {
  return path === null ? null : filters.value.get(path) ?? null
}

export function isGraphSeedFilter(value: unknown): value is GraphSeedFilter | null {
  if (value === null) return true
  if (typeof value !== 'object') return false
  const filter = value as Record<string, unknown>
  const refName = (name: unknown): name is string => typeof name === 'string' && name.startsWith('refs/') && name.length <= GRAPH_SEED_FILTER.maxRefLength
  return Array.isArray(filter.hiddenRefs) && filter.hiddenRefs.length <= GRAPH_SEED_FILTER.maxRefs && filter.hiddenRefs.every(refName)
    && (filter.soloRef === null || refName(filter.soloRef))
}

export function seedGraphFilter(path: string, filter: GraphSeedFilter | null): void {
  const normalized = filter === null || filter.hiddenRefs.length === 0 && filter.soloRef === null ? null
    : { hiddenRefs: [...new Set(filter.hiddenRefs)].sort(), soloRef: filter.soloRef }
  if (JSON.stringify(graphSeedFilterFor(path)) === JSON.stringify(normalized)) return
  const next = new Map(filters.value)
  if (normalized === null) next.delete(path)
  else next.set(path, normalized)
  filters.value = next
}

export function toggleHiddenGraphRef(path: string, name: string): void {
  const current = graphSeedFilterFor(path)
  const hidden = current?.hiddenRefs ?? []
  seedGraphFilter(path, { hiddenRefs: hidden.includes(name) ? hidden.filter(ref => ref !== name) : [...hidden, name], soloRef: null })
}

export function toggleSoloGraphRef(path: string, name: string): void {
  const current = graphSeedFilterFor(path)
  seedGraphFilter(path, { hiddenRefs: current?.hiddenRefs ?? [], soloRef: current?.soloRef === name ? null : name })
}

export function withGraphSeedFilter(state: WorktreeViewState): WorktreeViewState {
  return { ...state, graphSeedFilter: graphSeedFilterFor(state.worktreePath) }
}

export function clearGraphSeedFilters(): void { filters.value = new Map() }
