import { onScopeDispose, watch } from 'vue'
import type { Ref } from 'vue'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import { ISSUE_ASSETS, ISSUE_ASSET_PNG_SIGNATURE } from '@/constants/issueAssets'
import { commands } from '@/api/ipcCommands'
import { retryTransientRead } from '@/utils/ipcError'
export type IssueTrackerAssetOutcome = { kind: 'loaded'; bytes: Uint8Array } | { kind: 'missing' } | { kind: 'error' }
interface Request { reference: IssueHoverReference; assetId: string; path: string; generation: number; resolve: (value: IssueTrackerAssetOutcome) => void }
export function useIssueTrackerAssets(context: Readonly<Ref<string>>, repoPath: Readonly<Ref<string | null>>) {
  let generation = 0
  let active = 0
  let disposed = false
  const queue: Request[] = []
  function invalidate(): void {
    generation += 1
    for (const request of queue.splice(0)) request.resolve({ kind: 'missing' })
  }
  async function run(request: Request): Promise<void> {
    active += 1
    try {
      const result = await retryTransientRead(() => commands.getIssueTrackerAsset(request.path,
        request.reference.connectionId, request.reference.issueId, request.assetId))
      if (disposed || request.generation !== generation) { request.resolve({ kind: 'missing' }); return }
      if (result.status === 'error') { request.resolve({ kind: 'error' }); return }
      const bytes = result.data
      if (bytes.length > ISSUE_ASSETS.maxBytes || bytes.length < ISSUE_ASSET_PNG_SIGNATURE.length
        || !ISSUE_ASSET_PNG_SIGNATURE.every((value, index) => bytes[index] === value)
        || !bytes.every(value => Number.isInteger(value) && value >= 0 && value <= 255)) { request.resolve({ kind: 'error' }); return }
      request.resolve({ kind: 'loaded', bytes: Uint8Array.from(bytes) })
    } catch { request.resolve({ kind: 'error' }) }
    finally { active -= 1; drain() }
  }
  function drain(): void {
    while (!disposed && active < ISSUE_ASSETS.concurrent && queue.length > 0) {
      const request = queue.shift()
      if (request !== undefined) void run(request)
    }
  }
  function load(reference: IssueHoverReference, assetId: string): Promise<IssueTrackerAssetOutcome> {
    const path = repoPath.value
    if (disposed || path === null || active + queue.length >= ISSUE_ASSETS.pending) return Promise.resolve({ kind: 'missing' })
    return new Promise(resolve => {
      queue.push({ reference: { ...reference }, assetId, path, generation, resolve }); drain()
    })
  }
  watch([context, repoPath], invalidate, { flush: 'sync' })
  onScopeDispose(() => { disposed = true; invalidate() })
  return load
}
