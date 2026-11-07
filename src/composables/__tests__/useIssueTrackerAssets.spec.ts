import { createPinia, setActivePinia } from 'pinia'
import { effectScope, ref, shallowRef } from 'vue'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { useIssueTrackerAssets } from '@/composables/useIssueTrackerAssets'
import { useIssueAvatarAssets } from '@/composables/useIssueAvatarAssets'
import { useMessagesStore } from '@/stores/messages'
import { ISSUE_ASSETS, ISSUE_ASSET_COPY, ISSUE_ASSET_PNG_SIGNATURE } from '@/constants/issueAssets'
import { CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore'
import { IPC_JOB_CANCELLED_ERROR_CODE } from '@/constants/ipcContract'
const ipc = vi.hoisted(() => ({ getIssueTrackerAsset: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: ipc }))
const scopes: ReturnType<typeof effectScope>[] = []
beforeEach(() => { setActivePinia(createPinia()); vi.resetAllMocks() })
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
it('treats returned and rejected credential interruptions as missing assets', async () => {
  const { load } = loader()
  const reference = { connectionId: 'tracker', issueId: 'NGG-1' }
  for (const code of [CREDENTIAL_STORE_PENDING_CODE, IPC_JOB_CANCELLED_ERROR_CODE]) {
    ipc.getIssueTrackerAsset.mockResolvedValueOnce({ status: 'error', error: { code, message: 'Interrupted' } })
    expect(await load(reference, `returned-${code}`)).toEqual({ kind: 'missing' })
    ipc.getIssueTrackerAsset.mockRejectedValueOnce({ code, message: 'Interrupted' })
    expect(await load(reference, `rejected-${code}`)).toEqual({ kind: 'missing' })
  }
  expect(ipc.getIssueTrackerAsset).toHaveBeenCalledTimes(4)
  expect(useMessagesStore().items).toHaveLength(0)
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
  complete[0](valid)
  await vi.waitFor(() => expect(ipc.getIssueTrackerAsset).toHaveBeenLastCalledWith('/two', 'tracker', 'NGG-1', 'new-avatar'))
  for (const finish of complete.slice(1)) finish(valid)
  const stale = await Promise.all(requests)
  expect(stale).toHaveLength(ISSUE_ASSETS.pending)
  expect(stale).toEqual(Array.from({ length: ISSUE_ASSETS.pending }, () => ({ kind: 'missing' })))
  expect(await queued).toEqual({ kind: 'loaded', bytes: Uint8Array.from(ISSUE_ASSET_PNG_SIGNATURE) })
})

it('retries an avatar through IPC after its loader scope is disposed', async () => {
  const { load, path, scope } = loader()
  const current = shallowRef({ connectionId: 'tracker', issueId: 'NGG-1',
    project: { key: 'NGG', icon: { assetId: 'opaque-avatar' } }, assignees: [] })
  const identity = ref('tracker:NGG-1')
  ipc.getIssueTrackerAsset.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Offline' } })
    .mockResolvedValueOnce({ status: 'ok', data: [...ISSUE_ASSET_PNG_SIGNATURE] })
  scope.run(() => useIssueAvatarAssets(current, identity, load))
  await vi.waitFor(() => expect(useMessagesStore().items.some(item => item.source === ISSUE_ASSET_COPY.source)).toBe(true))
  const message = useMessagesStore().items.find(item => item.source === ISSUE_ASSET_COPY.source)
  expect(message).toBeDefined()
  path.value = '/two'
  scope.stop()

  await useMessagesStore().act(message!.id)
  expect(ipc.getIssueTrackerAsset).toHaveBeenCalledTimes(2)
  expect(ipc.getIssueTrackerAsset).toHaveBeenLastCalledWith('/one', 'tracker', 'NGG-1', 'opaque-avatar')
  expect(useMessagesStore().items.find(item => item.id === message?.id)).toBeUndefined()
})
