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
  watch([context, nodes], leave, { flush: 'sync' })
  onScopeDispose(leave)
  return { target, ancestry, dimUnrelated, enter, leave }
}
