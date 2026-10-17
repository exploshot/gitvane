import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia } from 'pinia'

import GcRemoteDeploymentConsentPanel from '@/components/organisms/GcRemoteDeploymentConsentPanel.vue'
import { REMOTE_PROTOCOL_VERSION } from '@/constants/remoteProtocol'
import { REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY } from '@/constants/remoteDeploymentConsent'
import { SSH_CONFIG_PORT } from '@/constants/remoteConnect'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { IpcError, RemoteDeploymentConsentGrant } from '@/types/generated/bindings'

const { listRemoteDeploymentConsent, revokeRemoteDeploymentConsent } = vi.hoisted(() => ({
  listRemoteDeploymentConsent: vi.fn(), revokeRemoteDeploymentConsent: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: { listRemoteDeploymentConsent, revokeRemoteDeploymentConsent } }))

enableAutoUnmount(afterEach)
beforeEach(() => { listRemoteDeploymentConsent.mockReset(); revokeRemoteDeploymentConsent.mockReset() })
afterEach(() => { document.body.innerHTML = '' })

const GRANT_A: RemoteDeploymentConsentGrant = {
  schemaVersion: 1, host: 'box-96core', user: 'ada', port: 22,
  artifacts: [{ target: 'x86_64-unknown-linux-gnu', binaryVersion: '0.9.0', protocolVersion: REMOTE_PROTOCOL_VERSION, sha256: 'a'.repeat(64), byteLength: 14_088_336 }],
  resources: [],
  grantedAtUnixSeconds: 1_700_000_000,
}
const GRANT_B: RemoteDeploymentConsentGrant = { ...GRANT_A, host: 'other-host' }
const IPC_ERROR: IpcError = { code: 'ipc', message: 'refused' }

function mountPanel() {
  return mount(GcRemoteDeploymentConsentPanel, { global: { plugins: [createPinia()], stubs: { teleport: true } } })
}

describe('GcRemoteDeploymentConsentPanel', () => {
  it('tracks one consent listing without rendering an inline loading note', async () => {
    let finish!: (value: unknown) => void
    listRemoteDeploymentConsent.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    const wrapper = mountPanel()
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks.filter(task => task.subject === REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.loading)).toHaveLength(1)
    expect(wrapper.find('[data-ui="remote-consent-grants.loading"]').exists()).toBe(false)
    finish({ status: 'ok', data: { schemaVersion: 1, grants: [], unreadableCount: 0 } })
    await flushPromises()
    expect(tasks.tasks.filter(task => task.subject === REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.loading)).toHaveLength(0)
  })

  it('labels a configured port in a saved approval', async () => {
    listRemoteDeploymentConsent.mockResolvedValue({
      status: 'ok', data: { schemaVersion: 1, grants: [{ ...GRANT_A, port: SSH_CONFIG_PORT }], unreadableCount: 0 },
    })
    const wrapper = mountPanel()
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-consent-grants.row.host"]').text()).toContain(REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.configuredPort)
  })

  it('lists approved hosts and shows an unreadable-record recovery notice without revoking anything', async () => {
    listRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, grants: [GRANT_A], unreadableCount: 1 } })
    const wrapper = mountPanel()
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-consent-grants.recovery"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.unreadable(1))).toHaveLength(1)
    expect(wrapper.get('[data-ui="remote-consent-grants.row.host"]').text()).toBe('ada@box-96core:22')
    expect(revokeRemoteDeploymentConsent).not.toHaveBeenCalled()
  })

  it('shows a distinct empty state when no host is approved', async () => {
    listRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, grants: [], unreadableCount: 0 } })
    const wrapper = mountPanel()
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-consent-grants.empty"]').text()).toBe(REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.empty)
  })

  it('surfaces a load failure distinctly from the empty state', async () => {
    listRemoteDeploymentConsent.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    const wrapper = mountPanel()
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-consent-grants.error"]').exists()).toBe(false)
    const failures = useMessagesStore().items.filter(item => item.text === IPC_ERROR.message)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="remote-consent-grants.empty"]').exists()).toBe(false)
  })

  it('publishes one listing failure when the consent read rejects', async () => {
    listRemoteDeploymentConsent.mockRejectedValue(IPC_ERROR)
    const wrapper = mountPanel()
    await flushPromises()
    const failures = useMessagesStore().items.filter(item => item.text === IPC_ERROR.message)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="remote-consent-grants.empty"]').exists()).toBe(false)
  })

  it.each(['returned', 'rejected'] as const)('ignores a consent read failure %s after the panel unmounts', async outcome => {
    let finish!: (value: unknown) => void
    listRemoteDeploymentConsent.mockReturnValueOnce(new Promise((resolve, reject) => {
      finish = outcome === 'returned' ? resolve : reject
    }))
    const wrapper = mountPanel()
    expect(listRemoteDeploymentConsent).toHaveBeenCalledOnce()
    wrapper.unmount()
    finish(outcome === 'returned' ? { status: 'error', error: IPC_ERROR } : IPC_ERROR)
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('revokes only after confirming, with the exact host target, then refreshes the list', async () => {
    listRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, grants: [GRANT_A], unreadableCount: 0 } })
    revokeRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: true })
    const wrapper = mountPanel()
    await flushPromises()
    await wrapper.get('[data-ui="remote-consent-grants.row.revoke"]').trigger('click')
    expect(revokeRemoteDeploymentConsent).not.toHaveBeenCalled()
    listRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, grants: [], unreadableCount: 0 } })
    await wrapper.get('[data-ui="remote-consent-grants.confirm.confirm"]').trigger('click')
    await flushPromises()
    expect(revokeRemoteDeploymentConsent).toHaveBeenCalledWith({ schemaVersion: 1, host: 'box-96core', user: 'ada', port: 22 })
    expect(wrapper.get('[data-ui="remote-consent-grants.empty"]').text()).toBe(REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.empty)
  })

  it('revokes the selected proxy route when one host has two approvals', async () => {
    const first = { ...GRANT_A, proxyCommand: 'ssh -W %h:%p gateway-a' }
    const second = { ...GRANT_A, proxyCommand: 'ssh -W %h:%p gateway-b' }
    listRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, grants: [first, second], unreadableCount: 0 } })
    revokeRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: true })
    const wrapper = mountPanel()
    await flushPromises()
    expect(wrapper.findAll('[data-ui="remote-consent-grants.row"]')).toHaveLength(2)
    expect(wrapper.findAll('[data-ui="remote-consent-grants.row.proxy-command"]').map(row => row.text())).toEqual([
      `SSH proxy command: ${first.proxyCommand}`, `SSH proxy command: ${second.proxyCommand}`,
    ])
    await wrapper.findAll('[data-ui="remote-consent-grants.row.revoke"]')[1]!.trigger('click')
    await wrapper.get('[data-ui="remote-consent-grants.confirm.confirm"]').trigger('click')
    await flushPromises()
    expect(revokeRemoteDeploymentConsent).toHaveBeenCalledWith({
      schemaVersion: 1, host: GRANT_A.host, user: GRANT_A.user, port: GRANT_A.port,
      proxyCommand: second.proxyCommand,
    })
  })

  it('blocks repeated revocation and keeps confirmation open when revocation is stale', async () => {
    listRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, grants: [GRANT_A, GRANT_B], unreadableCount: 0 } })
    let finishRevoke!: (result: { status: 'ok'; data: boolean }) => void
    revokeRemoteDeploymentConsent.mockReturnValue(new Promise(resolve => { finishRevoke = resolve }))
    const wrapper = mountPanel()
    await flushPromises()
    const revokeButtons = wrapper.findAll('[data-ui="remote-consent-grants.row.revoke"]')
    expect(revokeButtons).toHaveLength(2)
    await revokeButtons[0]!.trigger('click')
    const confirm = wrapper.get('[data-ui="remote-consent-grants.confirm.confirm"]')
    const rows = wrapper.findAll('[data-ui="remote-consent-grants.row"]')
    expect(rows.length).toBeGreaterThanOrEqual(1)
    await confirm.trigger('click')
    await confirm.trigger('click')
    await revokeButtons[1]!.trigger('click')
    expect(revokeRemoteDeploymentConsent).toHaveBeenCalledTimes(1)
    finishRevoke({ status: 'ok', data: false })
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-consent-grants.confirm.confirm"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="remote-consent-grants.confirm.body"]').exists()).toBe(true)
    expect(wrapper.find('[role="alertdialog"]').text()).toContain(REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.confirmTitle(GRANT_A.host))
    const staleNotices = useMessagesStore().items.filter(item => item.text === REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.staleNotice)
    expect(staleNotices).toHaveLength(1)
    expect(staleNotices[0]?.severity).toBe('warning')
    expect(staleNotices[0]?.count).toBe(1)
  })

  it('cancelling the confirmation revokes nothing', async () => {
    listRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, grants: [GRANT_A], unreadableCount: 0 } })
    const wrapper = mountPanel()
    await flushPromises()
    await wrapper.get('[data-ui="remote-consent-grants.row.revoke"]').trigger('click')
    await wrapper.get('[data-ui="remote-consent-grants.confirm.cancel"]').trigger('click')
    expect(revokeRemoteDeploymentConsent).not.toHaveBeenCalled()
  })

  it('routes revoke failures with revoke copy', async () => {
    listRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, grants: [GRANT_A], unreadableCount: 0 } })
    revokeRemoteDeploymentConsent.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    const wrapper = mountPanel()
    await flushPromises()
    await wrapper.get('[data-ui="remote-consent-grants.row.revoke"]').trigger('click')
    await wrapper.get('[data-ui="remote-consent-grants.confirm.confirm"]').trigger('click')
    await flushPromises()
    expect(useMessagesStore().items.at(-1)?.text).toBe(IPC_ERROR.message)
    expect(useMessagesStore().items.at(-1)?.source).toBe(REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.revoke)
    expect(useMessagesStore().items.filter(item => item.text === IPC_ERROR.message)).toHaveLength(1)
  })
})
