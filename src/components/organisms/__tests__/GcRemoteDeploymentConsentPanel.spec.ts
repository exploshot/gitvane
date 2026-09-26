import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRemoteDeploymentConsentPanel from '@/components/organisms/GcRemoteDeploymentConsentPanel.vue'
import { REMOTE_PROTOCOL_VERSION } from '@/constants/remoteProtocol'
import { REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY } from '@/constants/remoteDeploymentConsent'
import { SSH_CONFIG_PORT } from '@/constants/remoteConnect'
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
  grantedAtUnixSeconds: 1_700_000_000,
}
const IPC_ERROR: IpcError = { code: 'ipc', message: 'refused' }

function mountPanel() {
  return mount(GcRemoteDeploymentConsentPanel, { global: { stubs: { teleport: true } } })
}

describe('GcRemoteDeploymentConsentPanel', () => {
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
    expect(wrapper.get('[data-ui="remote-consent-grants.recovery"]').text()).toContain('1 saved approval record')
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
    expect(wrapper.get('[data-ui="remote-consent-grants.error"]').text()).toContain(IPC_ERROR.message)
    expect(wrapper.find('[data-ui="remote-consent-grants.empty"]').exists()).toBe(false)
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

  it('cancelling the confirmation revokes nothing', async () => {
    listRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, grants: [GRANT_A], unreadableCount: 0 } })
    const wrapper = mountPanel()
    await flushPromises()
    await wrapper.get('[data-ui="remote-consent-grants.row.revoke"]').trigger('click')
    await wrapper.get('[data-ui="remote-consent-grants.confirm.cancel"]').trigger('click')
    expect(revokeRemoteDeploymentConsent).not.toHaveBeenCalled()
  })
})
