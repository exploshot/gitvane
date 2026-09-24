import { errorMessage } from '@/utils/ipcError'
import { computed, onScopeDispose, shallowRef, watch, type Ref } from 'vue'

import type { GraphWorktree } from '@/composables/useGraphWorktrees'
import { INDEX_RECOVERY_MS } from '@/composables/useIndexedHistory'
import type { WorktreeRowGroup } from '@/composables/useIndexedRowMapping'
import { GRAPH_HOVER_NODE_LIMIT } from '@/constants/graphWorkspace'
import { INDEX_COPY, WIP_POSITION_CONCURRENCY } from '@/constants/indexedHistory'
import { commands } from '@/types/generated/bindings'
import type { CommitNode } from '@/types/generated/bindings'

/**
 * Resolves each worktree HEAD to its commit index, grouping worktrees that
 * share a HEAD. Before indexing starts it reads the bounded seed window;
 * once indexing is underway it looks up unique HEADs through the durable
 * index, bounded to two concurrent lookups and cached per snapshot.
 */
export function useWorktreeRowGroups(
  path: Ref<string | null>,
  snapshot: Ref<string | null>,
  indexedCount: Ref<number>,
  isComplete: Ref<boolean>,
  worktrees: Ref<readonly GraphWorktree[]>,
  seedCommits: Ref<readonly CommitNode[]>,
  report: (message: string | null) => void,
): Ref<readonly WorktreeRowGroup[]> {
  const positions = shallowRef(new Map<string, number>())
  const notFound = new Set<string>()
  const inFlight = new Set<string>()
  const queue: string[] = []
  const timers = new Set<ReturnType<typeof setTimeout>>()
  const seen = new Set<string>()
  const pendingRetry = new Set<string>()
  let generation = 0
  let physicalInFlight = 0
  let disposed = false

  function prune(desired: ReadonlySet<string>): void {
    if (disposed) return
    for (const head of seen) {
      if (!desired.has(head)) seen.delete(head)
    }
    for (const head of pendingRetry) {
      if (!desired.has(head)) pendingRetry.delete(head)
    }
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
  }

  function pump(owned: number): void {
    if (disposed || owned !== generation) return
    while (physicalInFlight < WIP_POSITION_CONCURRENCY && queue.length > 0) {
      const head = queue.shift() as string
      if (positions.value.has(head) || notFound.has(head) || inFlight.has(head)) continue
      inFlight.add(head)
      physicalInFlight += 1
      void lookup(owned, head)
    }
  }

  function enqueue(owned: number, heads: readonly string[]): void {
    if (disposed || owned !== generation) return
    const desired = new Set(worktrees.value.map(tree => tree.headOid))
    for (const head of heads) {
      if (!desired.has(head)) continue
      if (positions.value.has(head) || notFound.has(head) || inFlight.has(head) || queue.includes(head)) continue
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
      const desired = new Set(worktrees.value.map(tree => tree.headOid))
      if (!desired.has(head)) return
      if (result.status === 'error') throw new Error(result.error.message)
      const index = result.data
      if (index === null) {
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
        report(null)
        return
      }
      if (!Number.isSafeInteger(index) || index < 0) throw new Error(INDEX_COPY.invalidPosition)
      pendingRetry.delete(head)
      const next = new Map(positions.value)
      next.set(head, index)
      positions.value = next
      report(null)
    } catch (reason: unknown) {
      if (disposed || owned !== generation) return
      const desired = new Set(worktrees.value.map(tree => tree.headOid))
      if (!desired.has(head)) return
      report(errorMessage(reason, INDEX_COPY.indexUnavailable))
      const timer = setTimeout(() => {
        timers.delete(timer)
        if (disposed || owned !== generation) return
        const currentDesired = new Set(worktrees.value.map(tree => tree.headOid))
        if (!currentDesired.has(head)) return
        if (!queue.includes(head)) queue.push(head)
        pump(owned)
      }, INDEX_RECOVERY_MS)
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
  watch([path, snapshot, indexedCount, worktrees], ([repo, token, count, list]) => {
    if (disposed || repo === null || token === null || count === 0) return
    const desired = new Set(list.map(tree => tree.headOid))
    prune(desired)
    const fresh = [...desired].filter(head => !seen.has(head))
    for (const head of fresh) seen.add(head)
    enqueue(generation, fresh)
  }, { immediate: true })
  watch([indexedCount, isComplete], ([count]) => {
    if (disposed || path.value === null || snapshot.value === null || count === 0) return
    const desired = new Set(worktrees.value.map(tree => tree.headOid))
    prune(desired)
    enqueue(generation, [...pendingRetry])
  })

  const coldPositions = computed<ReadonlyMap<string, number>>(() => {
    const map = new Map<string, number>()
    const desired = new Set(worktrees.value.map(tree => tree.headOid))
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
