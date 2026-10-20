import { createPinia, setActivePinia } from 'pinia'
import { effectScope } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useRemoteDeploymentConsent } from '@/composables/useRemoteDeploymentConsent'
import { REMOTE_CONSENT_COPY as copy, remoteDeploymentConsentKey } from '@/constants/remoteDeploymentConsent'
import { REMOTE_PROTOCOL_VERSION } from '@/constants/remoteProtocol'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'
import type { IpcError, RemoteDeploymentConsentRequest, RemoteDeploymentTarget, Result } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  prepareRemoteDeploymentConsent: vi.fn(),
  prepareRemoteWorkerConsent: vi.fn(),
  grantRemoteDeploymentConsent: vi.fn(),
}))
vi.mock('@/api/ipcCommands', () => ({ commands }))

const TARGET: RemoteDeploymentTarget = { schemaVersion: 1, host: 'box-96core', user: 'ada', port: 22 }
const PREPARE_KEY = JSON.stringify([JSON.stringify([TARGET.schemaVersion, remoteDeploymentConsentKey(TARGET)]), false])
const REQUEST: RemoteDeploymentConsentRequest = {
  schemaVersion: 1,
  host: TARGET.host,
  user: TARGET.user,
  port: TARGET.port,
  remoteStagingPath: '~/.gitvane-stage-abcd1234abcd1234abcd1234abcd1234',
  remoteExecutableName: 'gitvane-daemon',
  remoteRuntimePath: '/tmp/gv-1000',
  artifacts: [{ target: 'x86_64-unknown-linux-gnu', binaryVersion: '0.9.0',
    protocolVersion: REMOTE_PROTOCOL_VERSION, sha256: 'a'.repeat(64), byteLength: 14_088_336 }],
  resources: [],
  resourceBundleStatus: 'available',
  runsAsInvokingSshUser: true,
  stagingRemovedAfterLaunch: true,
  stagingMayRemainAfterInterruptedUpload: true,
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
})
afterEach(() => vi.restoreAllMocks())

describe('useRemoteDeploymentConsent', () => {
  it('tracks preparation and grant as distinct remote-keyed jobs', async () => {
    let finishPrepare!: (value: unknown) => void
    commands.prepareRemoteDeploymentConsent.mockReturnValueOnce(new Promise(resolve => { finishPrepare = resolve }))
    const consent = useRemoteDeploymentConsent()
    const preparation = consent.prepare(TARGET)
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]).toMatchObject({ subject: copy.title, detail: copy.preparingJob,
      identityKey: PREPARE_KEY })
    finishPrepare({ status: 'ok', data: REQUEST })
    await preparation
    expect(tasks.tasks).toHaveLength(0)

    let finishGrant!: (value: unknown) => void
    commands.grantRemoteDeploymentConsent.mockReturnValueOnce(new Promise(resolve => { finishGrant = resolve }))
    const granting = consent.grant(REQUEST)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]).toMatchObject({ subject: copy.grantingJob,
      identityKey: remoteDeploymentConsentKey(REQUEST) })
    finishGrant({ status: 'ok', data: REQUEST })
    await granting
    expect(tasks.tasks).toHaveLength(0)
  })

  it('abandons invalidated preparation without publishing a stale failure', async () => {
    let finishPrepare!: (value: unknown) => void
    commands.prepareRemoteDeploymentConsent.mockReturnValueOnce(new Promise(resolve => { finishPrepare = resolve }))
    const consent = useRemoteDeploymentConsent()
    const preparation = consent.prepare(TARGET)
    expect(useBackgroundTasksStore().tasks).toHaveLength(1)
    consent.invalidatePrepare()
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    finishPrepare({ status: 'error', error: { code: 'remote_connect', message: 'refused' } })
    await preparation
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('publishes each failed phase once with its existing message', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_connect', message: 'refused' },
    })
    const consent = useRemoteDeploymentConsent()
    await consent.prepare(TARGET)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.text).toBe(`${copy.prepareFailedPrefix}refused`)
    expect(useMessagesStore().items[0]?.action).toBeDefined()
    expect(useMessagesStore().items[0]?.identity.kind).toBe('component-progress')
    expect(useBackgroundTasksStore().failures).toHaveLength(1)

    commands.grantRemoteDeploymentConsent.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_connect', message: 'refused' },
    })
    await consent.grant(REQUEST)
    expect(useMessagesStore().items).toHaveLength(2)
    expect(useMessagesStore().items[1]?.text).toBe(`${copy.grantFailedPrefix}refused`)
    expect(useBackgroundTasksStore().failures).toHaveLength(2)
  })

  it('retires a retained preparation Retry when its owner unmounts', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_connect', message: 'refused' },
    })
    const scope = effectScope()
    const consent = scope.run(useRemoteDeploymentConsent)!
    await consent.prepare(TARGET)
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    const failed = messages.items[0]!
    expect(failed.action?.disabled?.()).toBe(false)
    scope.stop()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ id: failed.id, text: `${copy.prepareFailedPrefix}refused` })
    expect(messages.items[0]?.action).toBeUndefined()
    await messages.act(failed.id)
    expect(commands.prepareRemoteDeploymentConsent).toHaveBeenCalledTimes(1)
  })

  it('retires the previous preparation Retry when a new target takes ownership', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_connect', message: 'refused' },
    }).mockResolvedValueOnce({ status: 'ok', data: REQUEST })
    const consent = useRemoteDeploymentConsent()
    await consent.prepare(TARGET)
    const failed = useMessagesStore().items[0]!
    await consent.prepare({ ...TARGET, host: 'another-host' })
    expect(useMessagesStore().items.find(item => item.id === failed.id)?.action).toBeUndefined()
  })

  it('prevents a duplicate grant while one is pending', async () => {
    let finishGrant!: (value: unknown) => void
    commands.grantRemoteDeploymentConsent.mockReturnValueOnce(new Promise(resolve => { finishGrant = resolve }))
    const consent = useRemoteDeploymentConsent()
    const firstGrant = consent.grant(REQUEST)
    const repeatedGrant = await consent.grant(REQUEST)
    expect(repeatedGrant).toBeNull()
    expect(commands.grantRemoteDeploymentConsent).toHaveBeenCalledTimes(1)
    finishGrant({ status: 'ok', data: REQUEST })
    await firstGrant
  })

  it('prevents another revocation until the active revocation and reload settle', async () => {
    let finishRevoke!: (value: Result<boolean, IpcError>) => void
    const workers = useRemoteWorkersStore()
    const revoke = vi.spyOn(workers, 'revokeRemoteConsentGrant')
      .mockImplementationOnce(() => new Promise<Result<boolean, IpcError>>(resolve => { finishRevoke = resolve }))
    vi.spyOn(workers, 'readRemoteConsentGrants').mockResolvedValue({ status: 'ok', data: {
      schemaVersion: 1, grants: [], unreadableCount: 0,
    } })
    const consent = useRemoteDeploymentConsent()
    const key = remoteDeploymentConsentKey(TARGET)
    const first = consent.revoke(TARGET, key)
    expect(consent.revokingKey.value).toBe(key)
    expect(await consent.revoke(TARGET, key)).toBe(false)
    expect(revoke).toHaveBeenCalledTimes(1)
    finishRevoke({ status: 'ok', data: true })
    expect(await first).toBe(true)
    expect(consent.revokingKey.value).toBeNull()
  })
})
