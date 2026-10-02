import { effectScope, ref } from 'vue'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { useIssueTrackerAssets } from '@/composables/useIssueTrackerAssets'
import { ISSUE_ASSETS, ISSUE_ASSET_PNG_SIGNATURE } from '@/constants/issueAssets'
const ipc = vi.hoisted(() => ({ getIssueTrackerAsset: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: ipc }))
const scopes: ReturnType<typeof effectScope>[] = []
beforeEach(() => vi.resetAllMocks())
afterEach(() => { for (const scope of scopes.splice(0)) scope.stop() })
function loader() {
  const context = ref('repository-one'); const path = ref<string | null>('/one')
  const scope = effectScope(); scopes.push(scope)
  const load = scope.run(() => useIssueTrackerAssets(context, path))!
  return { context, path, load, scope }
}
it('requests only scoped opaque assets through IPC and validates normalized PNG bytes', async () => {
  const { load } = loader()
  ipc.getIssueTrackerAsset.mockResolvedValueOnce({ status: 'ok', data: [...ISSUE_ASSET_PNG_SIGNATURE, 0] })
  const reference = { connectionId: 'tracker', issueId: 'NGG-1' }
  expect(await load(reference, 'opaque-avatar')).toEqual({ kind: 'loaded', bytes: Uint8Array.from([...ISSUE_ASSET_PNG_SIGNATURE, 0]) })
  expect(ipc.getIssueTrackerAsset).toHaveBeenCalledWith('/one', 'tracker', 'NGG-1', 'opaque-avatar')
  ipc.getIssueTrackerAsset.mockResolvedValueOnce({ status: 'ok', data: [...ISSUE_ASSET_PNG_SIGNATURE, 256] })
  expect(await load(reference, 'invalid')).toEqual({ kind: 'error' })
  ipc.getIssueTrackerAsset.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Unavailable' } })
  expect(await load(reference, 'failed')).toEqual({ kind: 'error' })
  ipc.getIssueTrackerAsset.mockRejectedValueOnce(new Error('offline'))
  expect(await load(reference, 'rejected')).toEqual({ kind: 'error' })
})
it('bounds outstanding work and rejects stale results while retaining occupied request slots', async () => {
  const { load, context, path } = loader()
  const complete: ((value: unknown) => void)[] = []
  ipc.getIssueTrackerAsset.mockImplementation(() => new Promise(resolve => { complete.push(resolve) }))
  const reference = { connectionId: 'tracker', issueId: 'NGG-1' }
  const requests = Array.from({ length: ISSUE_ASSETS.pending }, (_, i) => load(reference, `avatar-${i}`))
  expect(ipc.getIssueTrackerAsset).toHaveBeenCalledTimes(ISSUE_ASSETS.concurrent)
  expect(await load(reference, 'overflow')).toEqual({ kind: 'missing' })
  path.value = '/two'; context.value = 'repository-two'
  const queued = load(reference, 'new-avatar')
  expect(ipc.getIssueTrackerAsset).toHaveBeenCalledTimes(ISSUE_ASSETS.concurrent)
  const valid = { status: 'ok', data: [...ISSUE_ASSET_PNG_SIGNATURE] }
  complete[0](valid); await Promise.resolve(); await Promise.resolve()
  expect(ipc.getIssueTrackerAsset).toHaveBeenLastCalledWith('/two', 'tracker', 'NGG-1', 'new-avatar')
  for (const finish of complete.slice(1)) finish(valid)
  const stale = await Promise.all(requests)
  expect(stale).toHaveLength(ISSUE_ASSETS.pending)
  expect(stale).toEqual(Array.from({ length: ISSUE_ASSETS.pending }, () => ({ kind: 'missing' })))
  expect(await queued).toEqual({ kind: 'loaded', bytes: Uint8Array.from(ISSUE_ASSET_PNG_SIGNATURE) })
})
