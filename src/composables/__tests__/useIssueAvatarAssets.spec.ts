import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { effectScope, shallowRef } from 'vue'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { useIssueAvatarAssets } from '@/composables/useIssueAvatarAssets'
import type { AvatarIssue } from '@/composables/useIssueAvatarAssets'
import { useMessagesStore } from '@/stores/messages'
import { ISSUE_ASSET_COPY, ISSUE_ASSET_LOG_COPY, ISSUE_ASSET_SURFACES } from '@/constants/issueAssets'
import { CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore'
import { IPC_JOB_CANCELLED_ERROR_CODE } from '@/constants/ipcContract'
import type { IssueTrackerAssetLoader, IssueTrackerAssetOutcome } from '@/composables/useIssueTrackerAssets'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'

const NativeURL = URL
const create = vi.fn()
const revoke = vi.fn()
const scopes: ReturnType<typeof effectScope>[] = []

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  vi.stubGlobal('URL', class extends NativeURL { static createObjectURL = create; static revokeObjectURL = revoke })
})
afterEach(() => {
  for (const scope of scopes.splice(0)) scope.stop()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

function issue(assetId: string): AvatarIssue {
  return { connectionId: 'work', issueId: 'NGG-1', project: { key: 'NGG', icon: { assetId } }, assignees: [] }
}

function retryable<T extends (reference: IssueHoverReference, assetId: string) => Promise<IssueTrackerAssetOutcome>>(
  load: T): IssueTrackerAssetLoader {
  return Object.assign(load, { retryFor: (reference: IssueHoverReference, assetId: string) => () => load(reference, assetId) })
}

it('retries an avatar failure in Messages and revokes the loaded URL on replacement', async () => {
  const current = shallowRef<AvatarIssue | null>(issue('first'))
  const identity = shallowRef('work:NGG-1')
  const load = vi.fn().mockResolvedValueOnce({ kind: 'error' })
    .mockResolvedValue({ kind: 'loaded', bytes: new Uint8Array([1]) })
  create.mockReturnValueOnce('blob:first').mockReturnValueOnce('blob:second')
  const scope = effectScope(); scopes.push(scope)
  const avatars = scope.run(() => useIssueAvatarAssets(current, identity, retryable(load)))!
  await flushPromises()
  const message = useMessagesStore().items.find(item => item.source === ISSUE_ASSET_COPY.source)
  expect(message?.action?.label).toBe(ISSUE_ASSET_COPY.retry)
  await useMessagesStore().act(message!.id)
  await flushPromises()
  expect(avatars.urls.value.first).toBe('blob:first')
  expect(useMessagesStore().items.some(item => item.id === message?.id)).toBe(false)
  current.value = issue('second')
  await flushPromises()
  expect(revoke).toHaveBeenCalledWith('blob:first')
  expect(avatars.urls.value.second).toBe('blob:second')
  scope.stop()
  expect(revoke).toHaveBeenCalledWith('blob:second')
})

it('ignores an asset result from a previous issue generation', async () => {
  let finish!: (value: { kind: 'loaded'; bytes: Uint8Array }) => void
  const load = vi.fn().mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    .mockResolvedValueOnce({ kind: 'missing' })
  const current = shallowRef<AvatarIssue | null>(issue('first'))
  const identity = shallowRef('work:NGG-1')
  const scope = effectScope(); scopes.push(scope)
  const avatars = scope.run(() => useIssueAvatarAssets(current, identity, retryable(load)))!
  current.value = { ...issue('second'), issueId: 'NGG-2' }
  identity.value = 'work:NGG-2'
  finish({ kind: 'loaded', bytes: new Uint8Array([1]) })
  await flushPromises()
  expect(create).not.toHaveBeenCalled()
  expect(avatars.urls.value).toEqual({})
})
it('does not publish rejected credential interruptions from an avatar loader', async () => {
  const current = shallowRef<AvatarIssue | null>(issue('first'))
  const identity = shallowRef('work:NGG-1')
  const load = vi.fn().mockRejectedValueOnce({ code: CREDENTIAL_STORE_PENDING_CODE, message: 'Waiting' })
    .mockRejectedValueOnce({ code: IPC_JOB_CANCELLED_ERROR_CODE, message: 'Cancelled' })
  const scope = effectScope(); scopes.push(scope)
  scope.run(() => useIssueAvatarAssets(current, identity, retryable(load)))
  await flushPromises()
  current.value = issue('second')
  await flushPromises()
  expect(load).toHaveBeenCalledTimes(2)
  expect(useMessagesStore().items).toHaveLength(0)
})

it('keeps a failed avatar retryable after changing issues and unmounting', async () => {
  const current = shallowRef<AvatarIssue | null>(issue('first'))
  const identity = shallowRef('work:NGG-1')
  const load = vi.fn().mockResolvedValueOnce({ kind: 'error' })
    .mockResolvedValueOnce({ kind: 'missing' })
    .mockResolvedValueOnce({ kind: 'error' })
    .mockResolvedValueOnce({ kind: 'loaded', bytes: new Uint8Array([1]) })
  const scope = effectScope(); scopes.push(scope)
  scope.run(() => useIssueAvatarAssets(current, identity, retryable(load)))
  await flushPromises()
  const messages = useMessagesStore()
  const failed = messages.items.find(item => item.source === ISSUE_ASSET_COPY.source)
  expect(failed?.action?.label).toBe(ISSUE_ASSET_COPY.retry)

  current.value = { ...issue('second'), issueId: 'NGG-2' }
  identity.value = 'work:NGG-2'
  await flushPromises()
  expect(messages.items.find(item => item.id === failed?.id)).toBeDefined()
  scope.stop()
  expect(messages.items.find(item => item.id === failed?.id)?.action?.disabled?.()).not.toBe(true)

  await messages.act(failed!.id)
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.id).toBe(failed?.id)
  expect(messages.items[0]?.key).toBe(failed?.key)
  await messages.act(failed!.id)
  expect(load).toHaveBeenLastCalledWith({ connectionId: 'work', issueId: 'NGG-1' }, 'first')
  expect(messages.items.find(item => item.id === failed?.id)).toBeUndefined()
  expect(create).not.toHaveBeenCalled()
})

it('keeps a failed avatar retryable when its hovercard unmounts', async () => {
  const current = shallowRef<AvatarIssue | null>(issue('first'))
  const identity = shallowRef('work:NGG-1')
  const load = vi.fn().mockResolvedValueOnce({ kind: 'error' })
    .mockResolvedValue({ kind: 'missing' })
  const retry = vi.fn().mockResolvedValue({ kind: 'loaded', bytes: new Uint8Array([1]) })
  const assetLoader = Object.assign(load, { retryFor: () => retry })
  const scope = effectScope(); scopes.push(scope)
  scope.run(() => useIssueAvatarAssets(current, identity, assetLoader))
  await flushPromises()
  const messages = useMessagesStore()
  const failed = messages.items.find(item => item.source === ISSUE_ASSET_COPY.source)
  expect(failed).toBeDefined()

  scope.stop()
  expect(messages.items.find(item => item.id === failed?.id)).toBeDefined()
  await messages.act(failed!.id)
  expect(load).toHaveBeenCalledTimes(1)
  expect(retry).toHaveBeenCalledTimes(1)
  expect(messages.items.find(item => item.id === failed?.id)).toBeUndefined()
  expect(create).not.toHaveBeenCalled()
})

it('names the surface, subject and source host in the message and logs the failure once without the URL', async () => {
  const logged = vi.spyOn(console, 'error').mockImplementation(() => undefined)
  const current = shallowRef<AvatarIssue | null>({ ...issue('icon'),
    assignees: [{ login: 'octocat', avatar: { assetId: 'cat' } }] })
  const identity = shallowRef('work:NGG-1')
  const load = vi.fn().mockResolvedValue({ kind: 'error' })
  const host = 'avatars.githubusercontent.com'
  const scope = effectScope(); scopes.push(scope)
  scope.run(() => useIssueAvatarAssets(current, identity, retryable(load), () => host))
  await flushPromises()
  const messages = useMessagesStore()
  expect(messages.items.map(item => item.text).sort()).toEqual([
    ISSUE_ASSET_COPY.failed(ISSUE_ASSET_SURFACES.avatar, 'octocat', host),
    ISSUE_ASSET_COPY.failed(ISSUE_ASSET_SURFACES.projectIcon, 'NGG', host),
  ].sort())
  expect(messages.items[0]?.text).toContain(host)
  expect(logged).toHaveBeenCalledTimes(2)
  expect(logged).toHaveBeenCalledWith(ISSUE_ASSET_LOG_COPY, { surface: ISSUE_ASSET_SURFACES.avatar, host })
  expect(logged).toHaveBeenCalledWith(ISSUE_ASSET_LOG_COPY, { surface: ISSUE_ASSET_SURFACES.projectIcon, host })
  const failed = messages.items.find(item => item.text.includes('octocat'))
  await messages.act(failed!.id)
  expect(logged).toHaveBeenCalledTimes(2)
  logged.mockRestore()
})

it('falls back to the unknown host copy when the connection host is not known', async () => {
  vi.spyOn(console, 'error').mockImplementation(() => undefined)
  const current = shallowRef<AvatarIssue | null>(issue('icon'))
  const identity = shallowRef('work:NGG-1')
  const scope = effectScope(); scopes.push(scope)
  scope.run(() => useIssueAvatarAssets(current, identity, retryable(vi.fn().mockResolvedValue({ kind: 'error' }))))
  await flushPromises()
  expect(useMessagesStore().items[0]?.text).toBe(
    ISSUE_ASSET_COPY.failed(ISSUE_ASSET_SURFACES.projectIcon, 'NGG', ISSUE_ASSET_COPY.unknownHost))
})

it('resolves the message with its retry action when the image later renders', async () => {
  vi.spyOn(console, 'error').mockImplementation(() => undefined)
  const current = shallowRef<AvatarIssue | null>(issue('icon'))
  const identity = shallowRef('work:NGG-1')
  const load = vi.fn().mockResolvedValueOnce({ kind: 'loaded', bytes: new Uint8Array([1]) })
  create.mockReturnValue('blob:icon')
  const scope = effectScope(); scopes.push(scope)
  const avatars = scope.run(() => useIssueAvatarAssets(current, identity, retryable(load)))!
  await flushPromises()
  avatars.imageFailed('icon')
  const messages = useMessagesStore()
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.action?.label).toBe(ISSUE_ASSET_COPY.retry)
  expect(avatars.urls.value.icon).toBeUndefined()
  avatars.imageLoaded('icon')
  expect(messages.items).toHaveLength(0)
})

it('resolves the message when a later load of the same image succeeds after a transient failure', async () => {
  vi.spyOn(console, 'error').mockImplementation(() => undefined)
  const current = shallowRef<AvatarIssue | null>(issue('icon'))
  const identity = shallowRef('work:NGG-1')
  const load = vi.fn().mockResolvedValueOnce({ kind: 'error' })
    .mockResolvedValueOnce({ kind: 'loaded', bytes: new Uint8Array([1]) })
  create.mockReturnValue('blob:icon')
  const scope = effectScope(); scopes.push(scope)
  const avatars = scope.run(() => useIssueAvatarAssets(current, identity, retryable(load)))!
  await flushPromises()
  const messages = useMessagesStore()
  expect(messages.items).toHaveLength(1)
  current.value = issue('icon')
  await flushPromises()
  expect(avatars.urls.value.icon).toBe('blob:icon')
  expect(messages.items).toHaveLength(0)
})
