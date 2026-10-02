import { computed, onScopeDispose, ref, watch } from 'vue'
import type { Ref } from 'vue'

import { GRAPH_HOVER_DELAY_MS, GRAPH_HOVER_NODE_LIMIT } from '@/constants/graphWorkspace'
import type { CommitNode } from '@/types/generated/bindings'

export function useGraphHover(nodes: Readonly<Ref<readonly Pick<CommitNode, 'sha' | 'parents'>[]>>, context: Readonly<Ref<string>>) {
  const target = ref<string | null>(null)
  const parents = computed(() => new Map(nodes.value.slice(0, GRAPH_HOVER_NODE_LIMIT).map(node => [node.sha, node.parents])))
  const traversal = computed(() => {
    if (target.value === null) return { members: null, complete: true }
    const found = new Set<string>()
    const pending = [target.value]
    let complete = parents.value.has(target.value)
    while (pending.length > 0 && found.size < GRAPH_HOVER_NODE_LIMIT) {
      const sha = pending.pop()
      if (sha === undefined || found.has(sha)) continue
      found.add(sha)
      for (const parent of parents.value.get(sha) ?? []) {
        if (parents.value.has(parent)) pending.push(parent)
        else complete = false
      }
    }
    return { members: found, complete: complete && pending.length === 0 }
  })
  const ancestry = computed(() => traversal.value.members)
  const dimUnrelated = computed(() => traversal.value.complete)
  const dimmed = computed<ReadonlySet<string>>(() => {
    const result = new Set<string>()
    const selected = target.value
    if (selected === null || !parents.value.has(selected)) return result
    if (traversal.value.complete) {
      for (const sha of parents.value.keys()) if (!traversal.value.members?.has(sha)) result.add(sha)
      return result
    }
    const children = new Map<string, string[]>()
    for (const [sha, links] of parents.value) {
      for (const parent of links) {
        if (!parents.value.has(parent)) continue
        const entries = children.get(parent)
        if (entries === undefined) children.set(parent, [sha])
        else entries.push(sha)
      }
    }
    const pending = [selected]
    const visited = new Set<string>()
    const queued = new Set([selected])
    while (pending.length > 0 && visited.size < GRAPH_HOVER_NODE_LIMIT) {
      const sha = pending.pop()
      if (sha === undefined || visited.has(sha)) continue
      visited.add(sha)
      if (sha !== selected && !traversal.value.members?.has(sha)) result.add(sha)
      for (const child of children.get(sha) ?? []) {
        if (queued.has(child)) continue
        queued.add(child)
        pending.push(child)
      }
    }
    return result
  })
  let pendingTarget: string | null = null
  let timer: ReturnType<typeof setTimeout> | null = null
  function leave(): void {
    if (timer !== null) clearTimeout(timer)
    timer = null
    pendingTarget = null
    target.value = null
  }
  function enter(sha: string): void {
    if (pendingTarget === sha || target.value === sha) return
    leave()
    pendingTarget = sha
    timer = setTimeout(() => {
      timer = null
      pendingTarget = null
      target.value = sha
    }, GRAPH_HOVER_DELAY_MS)
  }
  function leaveWhenPointerExitsDocument(event: MouseEvent): void {
    if (event.relatedTarget === null) leave()
  }
  window.addEventListener('blur', leave)
  document.addEventListener('mouseout', leaveWhenPointerExitsDocument)
  watch([context, nodes], leave, { flush: 'sync' })
  onScopeDispose(() => {
    window.removeEventListener('blur', leave)
    document.removeEventListener('mouseout', leaveWhenPointerExitsDocument)
    leave()
  })
  return { target, ancestry, dimUnrelated, dimmed, enter, leave }
}
