import { shallowRef } from 'vue'

import type { WorktreeViewState } from '@/types/generated/bindings'

const pinnedRefs = shallowRef(new Map<string, string>())

function write(path: string, fullName: string | null): void {
  const current = pinnedRefs.value.get(path) ?? null
  if (current === fullName) return
  const next = new Map(pinnedRefs.value)
  if (fullName === null) next.delete(path)
  else next.set(path, fullName)
  pinnedRefs.value = next
}

export function graphPinFor(path: string | null): string | null {
  return path === null ? null : pinnedRefs.value.get(path) ?? null
}

export function seedGraphPin(path: string, fullName: string | null): void {
  write(path, fullName)
}

export function toggleGraphPin(path: string, fullName: string): void {
  write(path, graphPinFor(path) === fullName ? null : fullName)
}

export function reconcileGraphPin(path: string, availableRefs: readonly string[]): void {
  const pinned = graphPinFor(path)
  if (pinned !== null && !availableRefs.includes(pinned)) write(path, null)
}

export function withGraphPin(state: WorktreeViewState): WorktreeViewState {
  return { ...state, pinnedRef: graphPinFor(state.worktreePath) }
}

export function clearGraphPins(): void {
  pinnedRefs.value = new Map()
}
