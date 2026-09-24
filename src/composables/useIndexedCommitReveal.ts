import { onScopeDispose, watch, type Ref } from 'vue'

import { errorMessage } from '@/utils/ipcError'
import { commands } from '@/types/generated/bindings'
import { INDEX_RECOVERY_MS } from '@/composables/useIndexedHistory'
import { INDEX_COPY } from '@/constants/indexedHistory'

/** Locate a selected SHA without pulling the intervening history into the webview. */
export function useIndexedCommitReveal(
  path: Ref<string | null>, snapshot: Ref<string | null>, indexedCount: Ref<number>,
  complete: Ref<boolean>, target: Ref<{ sha: string } | null>,
  reveal: (index: number) => void, report: (message: string | null) => void,
): void {
  let generation = 0
  let busy = false
  let pending: (() => Promise<void>) | null = null
  function run(task: () => Promise<void>): void {
    if (busy) { pending = task; return }
    busy = true
    void task().finally(() => {
      busy = false
      const next = pending
      pending = null
      if (next !== null) run(next)
    })
  }
  let timer: ReturnType<typeof setTimeout> | null = null
  let revealed: { target: { sha: string }; snapshot: string } | null = null
  const stopTimer = () => { if (timer !== null) clearTimeout(timer); timer = null }
  watch([path, snapshot, indexedCount, complete, target], ([repo, token, count, done, selection]) => {
    const owned = ++generation
    stopTimer()
    pending = null
    if (repo === null || token === null || selection === null || (count === 0 && !done)) { report(null); return }
    if (revealed?.target === selection && revealed.snapshot === token) return
    const request = { repo, token, selection }
    async function locate(): Promise<void> {
      if (owned !== generation) return
      try {
        const result = await commands.getCommitPosition(request.repo, request.token, request.selection.sha)
        if (owned !== generation) return
        if (result.status === 'error') throw new Error(result.error.message)
        const index = result.data
        if (index === null) {
          report(done ? INDEX_COPY.commitNotInIndex : null)
          return // A growing index triggers the next lookup automatically.
        }
        if (!Number.isSafeInteger(index) || index < 0) throw new Error(INDEX_COPY.invalidPosition)
        if (index >= count) return // The writer advanced before the next status poll.
        revealed = { target: request.selection, snapshot: request.token }
        report(null)
        reveal(index)
      } catch (reason: unknown) {
        if (owned !== generation) return
        report(errorMessage(reason, INDEX_COPY.indexUnavailable))
        timer = setTimeout(() => { timer = null; run(locate) }, INDEX_RECOVERY_MS)
      }
    }
    run(locate)
  }, { immediate: true })
  onScopeDispose(() => { generation += 1; pending = null; stopTimer() })
}
