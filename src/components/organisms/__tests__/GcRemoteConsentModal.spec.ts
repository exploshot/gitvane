import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { nextTick } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRemoteConsentModal from '@/components/organisms/GcRemoteConsentModal.vue'
import { useMessagesStore } from '@/stores/messages'
import { REMOTE_PROTOCOL_VERSION } from '@/constants/remoteProtocol'
import { REMOTE_CONSENT_COPY } from '@/constants/remoteDeploymentConsent'
import { SSH_CONFIG_PORT } from '@/constants/remoteConnect'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import type { RemoteDeploymentConsentRequest, RemoteDeploymentTarget } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  prepareRemoteDeploymentConsent: vi.fn(), prepareRemoteWorkerConsent: vi.fn(), grantRemoteDeploymentConsent: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

enableAutoUnmount(afterEach)
afterEach(() => { document.body.innerHTML = '' })

const TARGET: RemoteDeploymentTarget = { schemaVersion: 1, host: 'box-96core', user: 'ada', port: 22 }

const REQUEST: RemoteDeploymentConsentRequest = {
  schemaVersion: 1,
  host: 'box-96core',
  user: 'ada',
  port: 22,
  remoteStagingPath: '~/.gitvane-stage-abcd1234abcd1234abcd1234abcd1234',
  remoteExecutableName: 'gitvane-daemon',
  remoteRuntimePath: '/tmp/gv-1000',
  artifacts: [{
    target: 'x86_64-unknown-linux-gnu',
    binaryVersion: '0.9.0',
    protocolVersion: REMOTE_PROTOCOL_VERSION,
    sha256: 'a1b2c3d4e5f60718293a4b5c6d7e8f90112233445566778899aabbccddeeff',
    byteLength: 14_088_336,
  }],
  resources: [],
  resourceBundleStatus: 'available',
  runsAsInvokingSshUser: true,
  stagingRemovedAfterLaunch: true,
  stagingMayRemainAfterInterruptedUpload: true,
}
const RESOURCE_REQUEST: RemoteDeploymentConsentRequest = {
  ...REQUEST, resources: [{ path: 'guest-image/kernel', sha256: 'b'.repeat(64), byteLength: 1024 }],
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  commands.prepareRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: REQUEST })
  commands.prepareRemoteWorkerConsent.mockResolvedValue({ status: 'ok', data: RESOURCE_REQUEST })
})

function mountModal(props: { open: boolean; target: RemoteDeploymentTarget | null; reapproval: boolean; contained?: boolean }) {
  return mount(GcRemoteConsentModal, { props, attachTo: document.body, global: { stubs: { teleport: true } } })
}

// see NGG-273: a stubbed teleport does not preserve the template ref GcModal's
// own focus trap binds to (its container stays null) - use the real Teleport,
// matching GcRemoteConnectDialog.spec.ts's teleported() convention, whenever
// a test asserts actual focus movement.
function mountModalTeleported(props: { open: boolean; target: RemoteDeploymentTarget | null; reapproval: boolean }) {
  return mount(GcRemoteConsentModal, { props, attachTo: document.body })
}

describe('GcRemoteConsentModal', () => {
  it('keeps approval disabled during preparation and tracks it in Background jobs', async () => {
    let finishPrepare!: (value: unknown) => void
    commands.prepareRemoteDeploymentConsent.mockReturnValueOnce(new Promise(resolve => { finishPrepare = resolve }))
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    const tasks = useBackgroundTasksStore()
    expect(wrapper.find('[data-ui="remote-consent.preparing"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="remote-consent.approve"]').attributes('disabled')).toBeDefined()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.detail).toBe(REMOTE_CONSENT_COPY.preparingJob)
    finishPrepare({ status: 'ok', data: REQUEST })
    await flushPromises()
    expect(tasks.tasks).toHaveLength(0)
    expect(wrapper.get('[data-ui="remote-consent.approve"]').attributes('disabled')).toBeUndefined()
  })

  it('previews guest resources only after a contained task asks for fresh approval', async () => {
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: true, contained: true })
    await flushPromises()
    expect(commands.prepareRemoteWorkerConsent).toHaveBeenCalledWith(TARGET)
    expect(commands.prepareRemoteDeploymentConsent).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="remote-consent.resources"]').exists()).toBe(true)
    expect(wrapper.text()).toContain(REMOTE_CONSENT_COPY.containedTitle)
  })

  it('refuses a contained resource approval when no verified bundle can be staged', async () => {
    commands.prepareRemoteWorkerConsent.mockResolvedValue({ status: 'ok', data: REQUEST })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: true, contained: true })
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-consent.approve"]').attributes('disabled')).toBeDefined()
    expect(commands.grantRemoteDeploymentConsent).not.toHaveBeenCalled()
  })
  it('reports an absent resource bundle status and requires a fresh preview', async () => {
    const incomplete = Object.fromEntries(Object.entries(REQUEST).filter(([key]) => key !== 'resourceBundleStatus'))
    commands.prepareRemoteDeploymentConsent.mockResolvedValueOnce({ status: 'ok', data: incomplete })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    expect(useMessagesStore().items.map(item => item.text)).toContain(REMOTE_CONSENT_COPY.missingResourceBundleStatus)
    expect(wrapper.find('[data-ui="remote-consent.contained-availability"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="remote-consent.approve"]').attributes('disabled')).toBeDefined()
    expect(wrapper.find('[data-ui="remote-consent.retry"]').exists()).toBe(false)
    const preparation = useMessagesStore().items.filter(item => item.text === REMOTE_CONSENT_COPY.missingResourceBundleStatus)
    expect(preparation).toHaveLength(1)
    await preparation[0]?.action?.run()
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-consent.contained-availability"]').text()).toBe(REMOTE_CONSENT_COPY.containedAvailable)
    expect(wrapper.get('[data-ui="remote-consent.approve"]').attributes('disabled')).toBeUndefined()
    expect(commands.grantRemoteDeploymentConsent).not.toHaveBeenCalled()
  })

  it('routes a preparation failure to one message retry without an inline action', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_connect', message: 'Host unavailable' },
    })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()

    const failures = useMessagesStore().items.filter(item => item.text.includes('Host unavailable'))
    expect(failures).toHaveLength(1)
    expect(failures[0]?.action).toBeDefined()
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useToastStore().items.filter(item => item.message.includes('Host unavailable'))).toHaveLength(1)
    expect(wrapper.find('[data-ui="remote-consent.retry"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="remote-consent.approve"]').attributes('disabled')).toBeDefined()

    await failures[0]?.action?.run()
    await flushPromises()
    expect(commands.prepareRemoteDeploymentConsent).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-ui="remote-consent.host"]').text()).toBe(TARGET.host)
    expect(useMessagesStore().items.filter(item => item.text.includes('Host unavailable'))).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useToastStore().items.filter(item => item.message.includes('Host unavailable'))).toHaveLength(0)
  })

  it('waits for preparation and refuses a second message retry while the first runs', async () => {
    let finishPrepare!: (value: unknown) => void
    commands.prepareRemoteDeploymentConsent.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_connect', message: 'Host unavailable' },
    }).mockReturnValueOnce(new Promise(resolve => { finishPrepare = resolve }))
    mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()

    const messages = useMessagesStore()
    const failures = messages.items.filter(item => item.text.includes('Host unavailable'))
    expect(failures).toHaveLength(1)
    const retry = failures[0]?.action
    expect(retry).toBeDefined()
    const firstRetry = retry?.run()
    const secondRetry = retry?.run()
    expect(commands.prepareRemoteDeploymentConsent).toHaveBeenCalledTimes(2)
    expect(useBackgroundTasksStore().tasks).toHaveLength(1)
    expect(retry?.disabled?.()).toBe(true)
    let finished = false
    void firstRetry?.then(() => { finished = true })
    await nextTick()
    expect(finished).toBe(false)

    finishPrepare({ status: 'ok', data: REQUEST })
    await Promise.all([firstRetry, secondRetry])
    await flushPromises()
    expect(finished).toBe(true)
    expect(commands.prepareRemoteDeploymentConsent).toHaveBeenCalledTimes(2)
    expect(messages.items.filter(item => item.text.includes('Host unavailable'))).toHaveLength(0)
  })
  it.each([false, true])('retires the retry when a %s consent modal closes', async contained => {
    const prepareCommand = contained ? commands.prepareRemoteWorkerConsent : commands.prepareRemoteDeploymentConsent
    prepareCommand.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_connect', message: 'Host unavailable' },
    })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: contained, contained })
    await flushPromises()

    const messages = useMessagesStore()
    const tasks = useBackgroundTasksStore()
    const failures = messages.items.filter(item => item.text.includes('Host unavailable'))
    expect(failures).toHaveLength(1)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]?.retry).toBeNull()
    const retry = failures[0]?.action

    await wrapper.setProps({ open: false, target: null })
    await flushPromises()
    expect(messages.items.filter(item => item.text.includes('Host unavailable'))).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(useToastStore().items.filter(item => item.message.includes('Host unavailable'))).toHaveLength(0)
    expect(retry?.disabled?.()).toBe(true)
    await retry?.run()
    expect(prepareCommand).toHaveBeenCalledTimes(1)

    await wrapper.setProps({ open: true, target: TARGET })
    await flushPromises()
    expect(prepareCommand).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-ui="remote-consent.approve"]').attributes('disabled')).toBeUndefined()
  })
  it('retires a contained consent retry when its panel unmounts', async () => {
    commands.prepareRemoteWorkerConsent.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_connect', message: 'Host unavailable' },
    })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: true, contained: true })
    await flushPromises()
    const messages = useMessagesStore()
    const failures = messages.items.filter(item => item.text.includes('Host unavailable'))
    expect(failures).toHaveLength(1)
    const retry = failures[0]?.action

    wrapper.unmount()
    expect(messages.items.filter(item => item.text.includes('Host unavailable'))).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useToastStore().items.filter(item => item.message.includes('Host unavailable'))).toHaveLength(0)
    await retry?.run()
    expect(commands.prepareRemoteWorkerConsent).toHaveBeenCalledTimes(1)
  })
  it('labels contained tasks unavailable when a host has no guest bundle while allowing daemon approval', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({
      status: 'ok', data: { ...REQUEST, resources: [], resourceBundleStatus: 'missing' },
    })
    commands.grantRemoteDeploymentConsent.mockResolvedValue({
      status: 'ok', data: { schemaVersion: 1, host: TARGET.host, user: TARGET.user,
        port: TARGET.port, artifacts: REQUEST.artifacts, resources: [], grantedAtUnixSeconds: 1_700_000_000 },
    })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-consent.contained-availability"]').text()).toContain('unavailable')
    expect(wrapper.find('[data-ui="remote-consent.resources"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-consent.artifact"]').exists()).toBe(true)
    await wrapper.get('[data-ui="remote-consent.approve"]').trigger('click')
    await flushPromises()
    expect(commands.grantRemoteDeploymentConsent).toHaveBeenCalledWith(expect.objectContaining({ resources: [] }))
    expect(wrapper.emitted('approve')).toHaveLength(1)
  })

  it('reports failed bundle verification to the message centre and keeps daemon approval available', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({
      status: 'ok', data: { ...REQUEST, resources: [], resourceBundleStatus: 'failedVerification' },
    })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-consent.contained-availability"]').text()).toContain('failed verification')
    expect(wrapper.get('[data-ui="remote-consent.approve"]').attributes('disabled')).toBeUndefined()
    expect(useMessagesStore().items.filter(item => item.text === REMOTE_CONSENT_COPY.containedFailedVerification)).toHaveLength(1)
  })

  it('publishes one consent grant failure from the remote worker store', async () => {
    const failure = 'Grant rejected'
    commands.grantRemoteDeploymentConsent.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: failure } })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    await wrapper.get('[data-ui="remote-consent.approve"]').trigger('click')
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === `${REMOTE_CONSENT_COPY.grantFailedPrefix}${failure}`)).toHaveLength(1)
  })

  it('shows an inherited port as an SSH configuration choice', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({
      status: 'ok', data: { ...REQUEST, port: SSH_CONFIG_PORT },
    })
    const wrapper = mountModal({
      open: true, target: { ...TARGET, port: SSH_CONFIG_PORT }, reapproval: false,
    })
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-consent.port"]').text()).toBe(REMOTE_CONSENT_COPY.configuredPort)
  })

  it('prepares and renders the host, remote path, version and digest from the DTO', async () => {
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: true, contained: true })
    await flushPromises()
    expect(commands.prepareRemoteWorkerConsent).toHaveBeenCalledWith(TARGET)
    expect(wrapper.get('[data-ui="remote-consent.host"]').text()).toBe('box-96core')
    expect(wrapper.find('[data-ui="remote-consent.staging-path"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="remote-consent.cleanup-text"]').text()).toBe(REMOTE_CONSENT_COPY.containedCleanup)
    expect(wrapper.get('[data-ui="remote-consent.artifact-version"]').text()).toBe('0.9.0')
    expect(wrapper.get('[data-ui="remote-consent.artifact"]').classes()).toContain('gc-surface--padding-sm')
    expect(wrapper.get('[data-ui="remote-consent.artifact-digest"]').attributes('title')).toBe(REQUEST.artifacts[0]!.sha256)
    expect(wrapper.get('[data-ui="remote-consent.resource"]').text()).toContain('guest-image/kernel')
    expect(wrapper.get('[data-ui="remote-consent.resource"]').classes()).toContain('gc-surface--raised')
    expect(wrapper.get('[data-ui="remote-consent.resource"] dd[title]').attributes('title')).toBe(RESOURCE_REQUEST.resources[0]!.sha256)
    expect(wrapper.get('[data-ui="remote-consent.runs-as-user"]').text()).toBe(REMOTE_CONSENT_COPY.runsAsUser)
  })

  it('explains host-key and authentication checks after consent discovery fails', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({
      status: 'error',
      error: {
        code: 'remote_connect',
        message: 'remote connection Capability process exited with status Some(255)',
        remoteConnect: { schemaVersion: 2, code: 'processExited', phase: 'capability', exitCode: 255, cleanupCode: null, stagingPath: null },
      },
    })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-consent.prepare-error"]').exists()).toBe(false)
    const error = useMessagesStore().items.at(-1)?.text ?? ''
    expect(error).toContain('host key')
    expect(error).toContain('SSH agent')
    expect(error).not.toContain('Some(255)')
  })

  it('explains staging policy refusal without suggesting host-key or SSH-agent fixes', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({
      status: 'error',
      error: {
        code: 'remote_connect',
        message: 'remote connection Capability process exited with status Some(125)',
        remoteConnect: { schemaVersion: 2, code: 'processExited', phase: 'capability', exitCode: 125, cleanupCode: null, stagingPath: null },
      },
    })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-consent.prepare-error"]').exists()).toBe(false)
    const error = useMessagesStore().items.at(-1)?.text ?? ''
    expect(error).toContain('deployment safety checks')
    expect(error).not.toContain('host key')
    expect(error).not.toContain('SSH agent')
    expect(error).not.toContain('Some(125)')
  })

  it('uses curated remote failure copy for other typed discovery errors', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({
      status: 'error',
      error: {
        code: 'remote_connect',
        message: 'remote connection Capability exceeded its deadline',
        remoteConnect: { schemaVersion: 2, code: 'timedOut', phase: 'capability', exitCode: null, cleanupCode: null, stagingPath: null },
      },
    })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-consent.prepare-error"]').exists()).toBe(false)
    const error = useMessagesStore().items.at(-1)?.text ?? ''
    expect(error).toContain('timed out')
    expect(error).not.toContain('Capability')
  })

  it('explains malformed capability output without claiming supported hosts are unsupported', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({
      status: 'error',
      error: {
        code: 'remote_connect',
        message: 'remote connection does not support this host',
        remoteConnect: { schemaVersion: 2, code: 'unsupportedHost', phase: 'capability', exitCode: null, cleanupCode: null, stagingPath: null },
      },
    })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-consent.prepare-error"]').exists()).toBe(false)
    const error = useMessagesStore().items.at(-1)?.text ?? ''
    expect(error).toContain('unexpected capability output')
    expect(error).toContain('shell startup (rc) files')
    expect(error).not.toContain('only to 64-bit Linux')
  })

  it('renders wording distinct from a first approval when the failure is consentArtifactUnapproved', async () => {
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: true })
    await flushPromises()
    const intro = wrapper.get('[data-ui="remote-consent.intro"]').text()
    expect(intro).toBe(REMOTE_CONSENT_COPY.reapprovalIntro)
    expect(intro).not.toBe(REMOTE_CONSENT_COPY.firstApprovalIntro)
  })

  it('states the conditional staging cleanup guarantee, not that staging is always removed', async () => {
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    const text = wrapper.get('[data-ui="remote-consent.cleanup-text"]').text()
    expect(text).toContain('removed automatically once the daemon launches')
    expect(text).toContain('interrupted')
    expect(text).toContain('can be left behind')
    expect(text.toLowerCase()).not.toBe('staging is always removed.')
  })

  it('does not default focus onto the approve control', async () => {
    mountModalTeleported({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    await nextTick()
    expect(document.body.querySelector('[data-ui="remote-consent.host"]')?.textContent).toBe('box-96core')
    expect(document.activeElement?.getAttribute('data-ui')).toBe('remote-consent.decline')
    expect(document.body.querySelector('[data-ui="remote-consent.approve"]')).not.toBeNull()
  })

  it('approving grants consent for the exact target and then emits approve', async () => {
    const grant = { schemaVersion: 1, host: 'box-96core', user: 'ada', port: 22, artifacts: REQUEST.artifacts, resources: REQUEST.resources, grantedAtUnixSeconds: 1_700_000_000 }
    commands.grantRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: grant })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    await wrapper.get('[data-ui="remote-consent.approve"]').trigger('click')
    await flushPromises()
    expect(commands.grantRemoteDeploymentConsent).toHaveBeenCalledWith(REQUEST)
    expect(wrapper.emitted('approve')).toHaveLength(1)
    expect(wrapper.emitted('decline')).toBeUndefined()
  })

  it('blocks every dismissal while granting and reports the confirmed approval', async () => {
    let finishGrant!: (value: unknown) => void
    commands.grantRemoteDeploymentConsent.mockImplementationOnce(() => new Promise(resolve => { finishGrant = resolve }))
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    await wrapper.get('[data-ui="remote-consent.approve"]').trigger('click')
    expect(wrapper.get('[data-ui="remote-consent.decline"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="remote-consent.approve"]').text()).toBe(REMOTE_CONSENT_COPY.approve)
    expect(wrapper.get('[data-ui="remote-consent.approve"]').attributes('aria-busy')).toBeUndefined()
    expect(useBackgroundTasksStore().tasks).toHaveLength(1)
    expect(useBackgroundTasksStore().tasks[0]?.subject).toBe(REMOTE_CONSENT_COPY.grantingJob)
    await wrapper.get('[data-ui="remote-consent.decline"]').trigger('click')
    await wrapper.get('[data-modal-close]').trigger('click')
    await wrapper.get('[role="alertdialog"]').trigger('keydown', { key: 'Escape' })
    expect(wrapper.emitted('decline')).toBeUndefined()
    finishGrant({ status: 'ok', data: { ...REQUEST, grantedAtUnixSeconds: 1_700_000_000 } })
    await flushPromises()
    expect(useBackgroundTasksStore().tasks).toHaveLength(0)
    expect(wrapper.emitted('approve')).toHaveLength(1)
    expect(wrapper.emitted('decline')).toBeUndefined()
  })

  it('discards a late prepare for a closed target before approving the newly opened target', async () => {
    const targetB: RemoteDeploymentTarget = { ...TARGET, host: 'box-backup' }
    const requestB: RemoteDeploymentConsentRequest = { ...REQUEST, host: targetB.host }
    let resolveA!: (value: { status: 'ok'; data: RemoteDeploymentConsentRequest }) => void
    let resolveB!: (value: { status: 'ok'; data: RemoteDeploymentConsentRequest }) => void
    commands.prepareRemoteDeploymentConsent
      .mockImplementationOnce(() => new Promise(resolve => { resolveA = resolve }))
      .mockImplementationOnce(() => new Promise(resolve => { resolveB = resolve }))
    commands.grantRemoteDeploymentConsent.mockResolvedValue({
      status: 'ok', data: { ...requestB, grantedAtUnixSeconds: 1_700_000_000 },
    })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await nextTick()
    await wrapper.setProps({ open: false, target: null })
    await wrapper.setProps({ open: true, target: targetB })
    resolveB({ status: 'ok', data: requestB })
    await flushPromises()
    resolveA({ status: 'ok', data: REQUEST })
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-consent.host"]').text()).toBe(targetB.host)
    await wrapper.get('[data-ui="remote-consent.approve"]').trigger('click')
    await flushPromises()
    expect(commands.grantRemoteDeploymentConsent).toHaveBeenCalledWith(requestB)
    expect(wrapper.emitted('approve')).toHaveLength(1)
  })

  it('keeps the latest prepare when the same target closes and reopens', async () => {
    const latestRequest: RemoteDeploymentConsentRequest = { ...REQUEST, remoteStagingPath: '~/.gitvane-stage-new' }
    let resolveFirst!: (value: { status: 'ok'; data: RemoteDeploymentConsentRequest }) => void
    commands.prepareRemoteDeploymentConsent
      .mockImplementationOnce(() => new Promise(resolve => { resolveFirst = resolve }))
      .mockResolvedValueOnce({ status: 'ok', data: latestRequest })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await nextTick()
    await wrapper.setProps({ open: false, target: null })
    await wrapper.setProps({ open: true, target: TARGET })
    await flushPromises()
    resolveFirst({ status: 'ok', data: REQUEST })
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-consent.staging-path"]').text()).toBe(latestRequest.remoteStagingPath)
  })

  it('does not approve a reopened target after it closes while a grant is pending', async () => {
    let finishGrant: (value: unknown) => void = () => { throw new Error('missing grant') }
    commands.grantRemoteDeploymentConsent.mockImplementationOnce(() => new Promise((resolve) => { finishGrant = resolve }))
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    await wrapper.get('[data-ui="remote-consent.approve"]').trigger('click')
    expect(commands.grantRemoteDeploymentConsent).toHaveBeenCalledOnce()
    await wrapper.get('[data-ui="remote-consent.decline"]').trigger('click')
    expect(wrapper.emitted('decline')).toBeUndefined()
    await wrapper.setProps({ open: false })
    await wrapper.setProps({ open: true })
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-consent.host"]').text()).toBe(TARGET.host)
    finishGrant({ status: 'ok', data: { ...REQUEST, grantedAtUnixSeconds: 1_700_000_000 } })
    await flushPromises()
    expect(wrapper.emitted('approve')).toBeUndefined()
    await wrapper.get('[data-ui="remote-consent.decline"]').trigger('click')
    expect(wrapper.emitted('decline')).toHaveLength(1)
  })

  it('shows and grants the resolved SSH proxy route', async () => {
    const proxyCommand = 'ssh -W %h:%p gateway-a'
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({
      status: 'ok', data: { ...REQUEST, proxyCommand },
    })
    commands.grantRemoteDeploymentConsent.mockResolvedValue({
      status: 'ok', data: { ...REQUEST, proxyCommand, grantedAtUnixSeconds: 1_700_000_000 },
    })
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-consent.proxy-command"]').text()).toBe(proxyCommand)
    await wrapper.get('[data-ui="remote-consent.approve"]').trigger('click')
    await flushPromises()
    expect(commands.grantRemoteDeploymentConsent).toHaveBeenCalledWith({ ...REQUEST, proxyCommand })
  })


  it('declining calls no IPC and records no consent', async () => {
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    await wrapper.get('[data-ui="remote-consent.decline"]').trigger('click')
    expect(commands.grantRemoteDeploymentConsent).not.toHaveBeenCalled()
    expect(wrapper.emitted('decline')).toHaveLength(1)
    expect(wrapper.emitted('approve')).toBeUndefined()
  })

  it('Escape declines and never approves', async () => {
    const wrapper = mountModal({ open: true, target: TARGET, reapproval: false })
    await flushPromises()
    await nextTick()
    const dialogElement = document.body.querySelector<HTMLElement>('[role="alertdialog"]')
    if (dialogElement === null) throw new Error('dialog is not rendered')
    dialogElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    await flushPromises()
    expect(commands.grantRemoteDeploymentConsent).not.toHaveBeenCalled()
    expect(wrapper.emitted('decline')).toBeTruthy()
    expect(wrapper.emitted('approve')).toBeUndefined()
  })
})
