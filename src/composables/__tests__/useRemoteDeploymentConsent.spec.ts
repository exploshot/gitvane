import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useRemoteDeploymentConsent } from '@/composables/useRemoteDeploymentConsent'
import { REMOTE_CONSENT_COPY as copy, remoteDeploymentConsentKey } from '@/constants/remoteDeploymentConsent'
import { REMOTE_PROTOCOL_VERSION } from '@/constants/remoteProtocol'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { RemoteDeploymentConsentRequest, RemoteDeploymentTarget } from '@/types/generated/bindings'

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
})
