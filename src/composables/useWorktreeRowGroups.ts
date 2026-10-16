import { computed, onScopeDispose, shallowRef, watch, type Ref } from 'vue'

import { errorMessage } from '@/utils/ipcError'
import type { GraphWorktree } from '@/composables/useGraphWorktrees'
import { INDEX_RECOVERY_MS } from '@/composables/useIndexedHistory'
import type { WorktreeRowGroup } from '@/composables/useIndexedRowMapping'
import { GRAPH_HOVER_NODE_LIMIT } from '@/constants/graphWorkspace'
import { INDEX_COPY, INDEX_RETRY_MULTIPLIER, WIP_POSITION_CONCURRENCY, WIP_POSITION_MAX_ATTEMPTS } from '@/constants/indexedHistory'
import { commands } from '@/api/ipcCommands'
import type { CommitNode } from '@/types/generated/bindings'

export function useWorktreeRowGroups(
  path: Ref<string | null>,
  snapshot: Ref<string | null>,
  indexedCount: Ref<number>,
  isComplete: Ref<boolean>,
  worktrees: Ref<readonly GraphWorktree[]>,
  seedCommits: Ref<readonly CommitNode[]>,
  report: (message: string | null) => void,
  resolved?: () => void,
): Ref<readonly WorktreeRowGroup[]> {
  const positions = shallowRef(new Map<string, number>())
  const notFound = new Set<string>()
  const inFlight = new Set<string>()
  const queue: string[] = []
  const timers = new Set<ReturnType<typeof setTimeout>>()
  const seen = new Set<string>()
  const pendingRetry = new Set<string>()
  const failures = new Map<string, number>()
  const dirtyHeads = computed<ReadonlySet<string>>(() => new Set(worktrees.value.filter(tree => tree.changeCount > 0).map(tree => tree.headOid)))
  let generation = 0
  let physicalInFlight = 0
  let disposed = false

  function exhausted(head: string): boolean {
    const attempts = failures.get(head)
    return attempts !== undefined && attempts >= WIP_POSITION_MAX_ATTEMPTS
  }

  function hasExhausted(): boolean {
    for (const head of dirtyHeads.value) {
      if (exhausted(head)) return true
    }
    return false
  }

  function reportResolved(): void {
    report(hasExhausted() ? INDEX_COPY.positionLookupFailed : null)
  }

  function prune(desired: ReadonlySet<string>): void {
    if (disposed) return
    let removedExhausted = false
    for (const head of seen) {
      if (!desired.has(head)) seen.delete(head)
    }
    for (const head of pendingRetry) {
      if (!desired.has(head)) pendingRetry.delete(head)
    }
    for (const head of failures.keys()) {
      if (!desired.has(head)) {
        removedExhausted ||= exhausted(head)
        failures.delete(head)
      }
    }
    if (removedExhausted) reportResolved()
    for (const head of notFound) {
      if (!desired.has(head)) notFound.delete(head)
    }
    for (let i = queue.length - 1; i >= 0; i -= 1) {
      if (!desired.has(queue[i]!)) queue.splice(i, 1)
    }
    let changed = false
    const next = new Map(positions.value)
    for (const head of next.keys()) {
      if (!desired.has(head)) {
        next.delete(head)
        changed = true
      }
    }
    if (changed) positions.value = next
  }

  function reset(): void {
    if (disposed) return
    generation += 1
    for (const timer of timers) clearTimeout(timer)
    timers.clear()
    positions.value = new Map()
    notFound.clear()
    inFlight.clear()
    queue.length = 0
    seen.clear()
    pendingRetry.clear()
    failures.clear()
    report(null)
  }

  function pump(owned: number): void {
    if (disposed || owned !== generation) return
    while (physicalInFlight < WIP_POSITION_CONCURRENCY && queue.length > 0) {
      const head = queue.shift() as string
      if (positions.value.has(head) || notFound.has(head) || inFlight.has(head)
        || exhausted(head)) continue
      inFlight.add(head)
      physicalInFlight += 1
      void lookup(owned, head)
    }
  }

  function enqueue(owned: number, heads: readonly string[]): void {
    if (disposed || owned !== generation) return
    const desired = dirtyHeads.value
    for (const head of heads) {
      if (!desired.has(head)) continue
      if (positions.value.has(head) || notFound.has(head) || inFlight.has(head) || queue.includes(head)
        || exhausted(head)) continue
      queue.push(head)
    }
    pump(owned)
  }

  async function lookup(owned: number, head: string): Promise<void> {
    try {
      const repo = path.value
      const token = snapshot.value
      if (disposed || repo === null || token === null || owned !== generation) return
      const dispatchedCount = indexedCount.value
      const dispatchedComplete = isComplete.value
      const result = await commands.getCommitPosition(repo, token, head)
      if (disposed || owned !== generation || token !== snapshot.value) return
      const desired = dirtyHeads.value
      if (!desired.has(head)) return
      if (result.status === 'error') throw new Error(result.error.message)
      const index = result.data
      if (index === null) {
        failures.delete(head)
        const progressAdvanced = indexedCount.value !== dispatchedCount || isComplete.value !== dispatchedComplete
        if (progressAdvanced) {
          pendingRetry.delete(head)
          if (!queue.includes(head)) queue.push(head)
        } else {
          if (isComplete.value) {
            notFound.add(head)
            pendingRetry.delete(head)
          } else {
            pendingRetry.add(head)
          }
        }
        reportResolved()
        if (!hasExhausted() && [...dirtyHeads.value].every(candidate => positions.value.has(candidate) || notFound.has(candidate))) resolved?.()
        return
      }
      if (!Number.isSafeInteger(index) || index < 0) throw new Error(INDEX_COPY.invalidPosition)
      failures.delete(head)
      pendingRetry.delete(head)
      const next = new Map(positions.value)
      next.set(head, index)
      positions.value = next
      reportResolved()
      if (!hasExhausted() && [...dirtyHeads.value].every(candidate => positions.value.has(candidate) || notFound.has(candidate))) resolved?.()
    } catch (reason: unknown) {
      if (disposed || owned !== generation) return
      const desired = dirtyHeads.value
      if (!desired.has(head)) return
      pendingRetry.delete(head)
      const previousAttempts = failures.get(head)
      const attempts = previousAttempts === undefined ? 1 : previousAttempts + 1
      failures.set(head, attempts)
      if (attempts >= WIP_POSITION_MAX_ATTEMPTS) {
        report(INDEX_COPY.positionLookupFailed)
        return
      }
      report(hasExhausted() ? INDEX_COPY.positionLookupFailed : errorMessage(reason, INDEX_COPY.indexUnavailable))
      const timer = setTimeout(() => {
        timers.delete(timer)
        if (disposed || owned !== generation) return
        const currentDesired = dirtyHeads.value
        if (!currentDesired.has(head)) return
        if (!queue.includes(head)) queue.push(head)
        pump(owned)
      }, INDEX_RECOVERY_MS * INDEX_RETRY_MULTIPLIER ** (attempts - 1))
      timers.add(timer)
      return
    } finally {
      physicalInFlight -= 1
      if (!disposed && owned === generation) {
        inFlight.delete(head)
      }
      if (!disposed) {
        pump(generation)
      }
    }
  }

  watch([path, snapshot], () => reset())
  watch([path, snapshot, indexedCount, worktrees], ([repo, token, count]) => {
    if (disposed || repo === null || token === null || count === 0) return
    const desired = dirtyHeads.value
    prune(desired)
    const fresh = [...desired].filter(head => !seen.has(head))
    for (const head of fresh) seen.add(head)
    enqueue(generation, fresh)
  }, { immediate: true })
  watch([indexedCount, isComplete], ([count]) => {
    if (disposed || path.value === null || snapshot.value === null || count === 0) return
    const desired = dirtyHeads.value
    prune(desired)
    enqueue(generation, [...pendingRetry])
  })

  const coldPositions = computed<ReadonlyMap<string, number>>(() => {
    const map = new Map<string, number>()
    const desired = new Set(dirtyHeads.value)
    if (desired.size === 0) return map
    const seeds = seedCommits.value
    for (let index = 0; index < Math.min(seeds.length, GRAPH_HOVER_NODE_LIMIT); index += 1) {
      const commit = seeds[index]
      if (commit !== undefined && desired.delete(commit.sha)) map.set(commit.sha, index)
      if (desired.size === 0) break
    }
    return map
  })

  const groups = computed<readonly WorktreeRowGroup[]>(() => {
    const resolved = indexedCount.value === 0 ? coldPositions.value : positions.value
    const byPosition = new Map<number, GraphWorktree[]>()
    for (const tree of worktrees.value) {
      if (tree.changeCount === 0) continue
      const position = resolved.get(tree.headOid)
      if (position === undefined) continue
      const attached = byPosition.get(position)
      if (attached === undefined) byPosition.set(position, [tree])
      else attached.push(tree)
    }
    return [...byPosition.entries()]
      .map(([commitPosition, attached]) => ({ commitPosition, worktrees: attached }))
      .sort((left, right) => left.commitPosition - right.commitPosition)
  })

  onScopeDispose(() => {
    disposed = true
    generation += 1
    for (const timer of timers) clearTimeout(timer)
    timers.clear()
    queue.length = 0
  })
  return groups
}
