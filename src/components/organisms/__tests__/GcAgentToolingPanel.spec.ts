import { flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { useMessagesStore } from '@/stores/messages'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcAgentToolingPanel from '@/components/organisms/GcAgentToolingPanel.vue'
import { AGENT_TOOLING_COPY as copy, AGENT_TOOLING_REFUSAL_COPY } from '@/constants/agentTooling'
import { useAgentToolingStore } from '@/stores/agentTooling'
import type { IpcError, IpcAgentToolingRefusal, McpServerActivation, RunToolGrantPreview, ToolCallRecord } from '@/types/generated/bindings'

const ipc = vi.hoisted(() => ({
  AgentToolingApiError: class extends Error {
    constructor(readonly ipcError: IpcError) { super(ipcError.message) }
  },
  previewRunToolGrant: vi.fn(), approveRunToolGrant: vi.fn(), listRunToolCalls: vi.fn(),
  setMcpServerActivation: vi.fn(), getToolApprovalScope: vi.fn(), setToolApprovalScope: vi.fn(),
  getToolingConfigurationStatus: vi.fn(),
}))
vi.mock('@/api/agentTooling', () => ipc)

const repositoryPath = '/repos/example'
const runId = 'a'.repeat(32)
const digestA = 'a'.repeat(64)
const digestB = 'b'.repeat(64)
const serverId = 'server.one'
let recordedActivation: McpServerActivation | null = null
let effectiveDigest = digestA
const futureExpiryMs = 60_000
const expiryStartMs = 1_000_000
const preview: RunToolGrantPreview = {
  runId, fence: 1, server: 'gitvane', configurationDigest: digestA,
  roleTemplate: { role: 'author', tools: ['repository_status', 'commit_diff', 'commit_proposal'] },
  policyDecisions: [
    { tool: 'repository_status', decision: 'allowed' },
    { tool: 'commit_diff', decision: { denied: { source: 'repositoryPolicy' } } },
    { tool: 'commit_proposal', decision: 'allowed' },
  ],
}

function panel() {
  const pinia = createPinia()
  const wrapper = mount(GcAgentToolingPanel, { props: { repositoryPath, runId }, global: { plugins: [pinia] } })
  return { wrapper, store: useAgentToolingStore(pinia) }
}

function toolingRefusal(reason: IpcAgentToolingRefusal): Error {
  return new ipc.AgentToolingApiError({
    code: 'agent_tooling_denied', message: 'raw IPC text', refusal: { kind: 'agentTooling', reason },
  } as IpcError)
}

beforeEach(() => {
  vi.resetAllMocks()
  recordedActivation = null
  effectiveDigest = digestA
  ipc.getToolApprovalScope.mockResolvedValue('global')
  ipc.previewRunToolGrant.mockResolvedValue(preview)
  ipc.listRunToolCalls.mockResolvedValue([])
  ipc.setToolApprovalScope.mockImplementation(async scope => scope)
  ipc.approveRunToolGrant.mockImplementation(async () => ({ runId, fence: 1, configurationDigest: digestA,
    approvedTools: ['repository_status'], expiresAtMs: Date.now() + futureExpiryMs }))
  ipc.getToolingConfigurationStatus.mockImplementation(async () => ({
    servers: [{ serverId, effectiveDigest, definition: { id: serverId, transport: 'guestStdio', executable: '/bin/server', workdir: null },
      activation: recordedActivation }],
    approvalScope: 'global', approvedTools: [],
  }))
  ipc.setMcpServerActivation.mockImplementation(async (_path, selectedId, definitionDigest, active) => {
    recordedActivation = { repositoryIdentity: 'repository', serverId: selectedId, definitionDigest, active, updatedAtMs: Date.now() }
    return recordedActivation
  })
})

afterEach(() => { vi.useRealTimers() })

describe('agent tooling panel', () => {
  it('shows policy denial and defaults approval scope to Global', async () => {
    const { wrapper } = panel()
    await flushPromises()
    expect(ipc.previewRunToolGrant).toHaveBeenCalledWith(repositoryPath, runId)
    expect(wrapper.get('[data-ui="agent-tooling.scope-select"]').element).toHaveProperty('value', 'global')
    expect(wrapper.get('[data-ui="agent-tooling.decision.commit_diff"]').text()).toBe('Denied: Repository policy')
    expect(wrapper.findAll('input[type="checkbox"]')).toHaveLength(2)
    await wrapper.get('[data-ui="agent-tooling.scope-select"]').setValue('per_run')
    await flushPromises()
    expect(ipc.setToolApprovalScope).toHaveBeenCalledWith('per_run')
    wrapper.unmount()
  })

  it('marks an issued grant stale after its configuration digest changes', async () => {
    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('input[aria-label="Repository status"]').setValue(true)
    await wrapper.get('[data-ui="agent-tooling.approve"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-tooling.grant-state"]').text()).toBe(copy.grantCurrent)
    ipc.previewRunToolGrant.mockResolvedValueOnce({ ...preview, configurationDigest: digestB })
    await store.refreshPreview()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-tooling.grant-state"]').text()).toBe(copy.grantStale)
    wrapper.unmount()
  })

  it('expires an issued grant when its deadline passes without another store action', async () => {
    vi.useFakeTimers({ toFake: ['Date', 'setTimeout', 'clearTimeout'] })
    vi.setSystemTime(expiryStartMs)
    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('input[aria-label="Repository status"]').setValue(true)
    await wrapper.get('[data-ui="agent-tooling.approve"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-tooling.grant-state"]').text()).toBe(copy.grantCurrent)
    await vi.advanceTimersByTimeAsync(futureExpiryMs - 1)
    await flushPromises()
    expect(store.grantState).toBe('current')
    expect(wrapper.get('[data-ui="agent-tooling.grant-state"]').text()).toBe(copy.grantCurrent)
    await vi.advanceTimersByTimeAsync(1)
    await flushPromises()
    expect(store.grantState).toBe('expired')
    expect(wrapper.get('[data-ui="agent-tooling.grant-state"]').text()).toBe(copy.grantExpired)
    expect(store.grant?.expiresAtMs).toBe(expiryStartMs + futureExpiryMs)
    wrapper.unmount()
    expect(vi.getTimerCount()).toBe(0)
  })

  it('clears the grant expiry timer when the store is disposed', async () => {
    vi.useFakeTimers({ toFake: ['Date', 'setTimeout', 'clearTimeout'] })
    vi.setSystemTime(expiryStartMs)
    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('input[aria-label="Repository status"]').setValue(true)
    await wrapper.get('[data-ui="agent-tooling.approve"]').trigger('click')
    await flushPromises()
    expect(store.grantState).toBe('current')
    expect(vi.getTimerCount()).toBeGreaterThan(0)
    store.$dispose()
    expect(vi.getTimerCount()).toBe(0)
    wrapper.unmount()
  })

  it('restores the displayed approval scope when the change is refused', async () => {
    ipc.setToolApprovalScope.mockRejectedValueOnce(toolingRefusal('denied'))
    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('[data-ui="agent-tooling.scope-select"]').setValue('per_run')
    await flushPromises()
    expect(store.scope).toBe('global')
    expect(wrapper.get('[data-ui="agent-tooling.scope-select"]').element).toHaveProperty('value', 'global')
    const published = useMessagesStore().items.filter(item => item.text === AGENT_TOOLING_REFUSAL_COPY.denied)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(store.error?.refusal).toBe('denied')
    wrapper.unmount()
  })

  it('renders distinct typed refusals for preview, audit and approval failures', async () => {
    ipc.previewRunToolGrant.mockRejectedValueOnce(toolingRefusal('staleGrant'))
    ipc.listRunToolCalls.mockRejectedValueOnce(toolingRefusal('timedOut'))
    const { wrapper, store } = panel()
    await flushPromises()
    expect(store.previewError?.refusal).toBe('staleGrant')
    const previewFailures = useMessagesStore().items.filter(item => item.text === AGENT_TOOLING_REFUSAL_COPY.staleGrant)
    expect(previewFailures).toHaveLength(1)
    expect(previewFailures[0]?.count).toBe(1)
    expect(store.auditError?.refusal).toBe('timedOut')
    const auditFailures = useMessagesStore().items.filter(item => item.text === AGENT_TOOLING_REFUSAL_COPY.timedOut)
    expect(auditFailures).toHaveLength(1)
    expect(auditFailures[0]?.count).toBe(1)
    await store.refreshPreview()
    await flushPromises()
    ipc.approveRunToolGrant.mockRejectedValueOnce(toolingRefusal('serverActivationRejected'))
    await wrapper.get('input[aria-label="Repository status"]').setValue(true)
    await wrapper.get('[data-ui="agent-tooling.approve"]').trigger('click')
    await flushPromises()
    expect(store.error?.refusal).toBe('serverActivationRejected')
    const approvalFailures = useMessagesStore().items.filter(item => item.text === AGENT_TOOLING_REFUSAL_COPY.serverActivationRejected)
    expect(approvalFailures).toHaveLength(1)
    expect(approvalFailures[0]?.count).toBe(1)
    expect(wrapper.text()).not.toContain('raw IPC text')
    wrapper.unmount()
  })

  it('loads configured definitions and uses the listed digest for activation', async () => {
    const { wrapper, store } = panel()
    await flushPromises()
    expect(ipc.getToolingConfigurationStatus).toHaveBeenCalledWith(repositoryPath, runId)
    expect(store.configuration?.servers).toHaveLength(1)
    expect(wrapper.get('[data-ui="agent-tooling.server-select"]').text()).toContain(serverId)
    await wrapper.get('[data-ui="agent-tooling.server-select"]').setValue(serverId)
    expect(wrapper.get('[data-ui="agent-tooling.effective-digest"]').text()).toContain(digestA)
    await wrapper.get('[data-ui="agent-tooling.activate"]').trigger('click')
    await flushPromises()
    expect(ipc.setMcpServerActivation).toHaveBeenCalledWith(repositoryPath, serverId, digestA, true)
    expect(ipc.getToolingConfigurationStatus).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-ui="agent-tooling.activation-state"]').text()).toBe(copy.activationCurrent)
    expect(wrapper.get('[data-ui="agent-tooling.recorded-digest"]').text()).toContain(digestA)
    effectiveDigest = digestB
    await store.refreshConfiguration()
    await flushPromises()
    expect(wrapper.get('[data-ui="agent-tooling.activation-state"]').text()).toBe(copy.activationStale)
    expect(wrapper.get('[data-ui="agent-tooling.recorded-digest"]').text()).toContain(digestA)
    await wrapper.get('[data-ui="agent-tooling.activate"]').trigger('click')
    await flushPromises()
    expect(ipc.setMcpServerActivation).toHaveBeenLastCalledWith(repositoryPath, serverId, digestB, true)
    expect(wrapper.get('[data-ui="agent-tooling.activation-state"]').text()).toBe(copy.activationCurrent)
    wrapper.unmount()
  })

  it('deactivates a stale configured server with its recorded digest', async () => {
    recordedActivation = { repositoryIdentity: 'repository', serverId, definitionDigest: digestA,
      active: true, updatedAtMs: Date.now() }
    effectiveDigest = digestB
    ipc.setMcpServerActivation.mockImplementationOnce(async (_path, selectedId, definitionDigest, active) => {
      if (selectedId !== serverId || definitionDigest !== digestA || active) {
        throw toolingRefusal('serverActivationRejected')
      }
      recordedActivation = { repositoryIdentity: 'repository', serverId, definitionDigest, active, updatedAtMs: Date.now() }
      return recordedActivation
    })
    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('[data-ui="agent-tooling.server-select"]').setValue(serverId)
    expect(wrapper.get('[data-ui="agent-tooling.activation-state"]').text()).toBe(copy.activationStale)
    await wrapper.get('[data-ui="agent-tooling.deactivate"]').trigger('click')
    await flushPromises()
    expect(ipc.setMcpServerActivation).toHaveBeenCalledWith(repositoryPath, serverId, digestA, false)
    expect(store.error).toBeNull()
    expect(recordedActivation?.active).toBe(false)
    wrapper.unmount()
  })

  it('deactivates an orphaned active server without allowing activation', async () => {
    const orphanServerId = 'removed.server'
    recordedActivation = { repositoryIdentity: 'repository', serverId: orphanServerId, definitionDigest: digestB,
      active: true, updatedAtMs: Date.now() }
    ipc.getToolingConfigurationStatus.mockImplementation(async () => ({
      servers: [{ serverId: orphanServerId, effectiveDigest: digestB, definition: null, activation: recordedActivation }],
      approvalScope: 'global', approvedTools: [],
    }))
    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('[data-ui="agent-tooling.server-select"]').setValue(orphanServerId)
    expect(wrapper.get('[data-ui="agent-tooling.activate"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="agent-tooling.deactivate"]').attributes('disabled')).toBeUndefined()
    expect(wrapper.get('[data-ui="agent-tooling.recorded-digest"]').text()).toContain(digestB)
    await store.setActivation(orphanServerId, true)
    expect(ipc.setMcpServerActivation).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="agent-tooling.deactivate"]').trigger('click')
    await flushPromises()
    expect(ipc.setMcpServerActivation).toHaveBeenCalledWith(repositoryPath, orphanServerId, digestB, false)
    expect(store.error).toBeNull()
    expect(wrapper.get('[data-ui="agent-tooling.activation-state"]').text()).toBe(copy.orphanedInactive)
    wrapper.unmount()
  })

  it('shows persisted and orphaned activations after reopening', async () => {
    const first = panel()
    await flushPromises()
    await first.wrapper.get('[data-ui="agent-tooling.server-select"]').setValue(serverId)
    await first.wrapper.get('[data-ui="agent-tooling.activate"]').trigger('click')
    await flushPromises()
    first.wrapper.unmount()
    const orphan = { repositoryIdentity: 'repository', serverId: 'removed.server', definitionDigest: digestB,
      active: true, updatedAtMs: Date.now() }
    ipc.getToolingConfigurationStatus.mockImplementation(async () => ({
      servers: [{ serverId, effectiveDigest, definition: { id: serverId, transport: 'guestStdio', executable: '/bin/server', workdir: null },
        activation: recordedActivation },
      { serverId: orphan.serverId, effectiveDigest: digestB, definition: null, activation: orphan }],
      approvalScope: 'global', approvedTools: [],
    }))
    const second = panel()
    await flushPromises()
    expect(second.wrapper.get('[data-ui="agent-tooling.activations"]').text()).toContain(`${serverId}: ${copy.activationCurrent}`)
    expect(second.wrapper.get('[data-ui="agent-tooling.orphaned-activations"]').text()).toContain(orphan.serverId)
    await second.wrapper.get('[data-ui="agent-tooling.server-select"]').setValue(serverId)
    expect(second.wrapper.get('[data-ui="agent-tooling.activation-state"]').text()).toBe(copy.activationCurrent)
    second.wrapper.unmount()
  })

  it('keeps typed refusal when listing activation is rejected', async () => {
    ipc.getToolingConfigurationStatus.mockRejectedValueOnce(toolingRefusal('serverActivationRejected'))
    const { wrapper, store } = panel()
    await flushPromises()
    expect(store.configurationError?.refusal).toBe('serverActivationRejected')
    const published = useMessagesStore().items.filter(item => item.text === AGENT_TOOLING_REFUSAL_COPY.serverActivationRejected)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(wrapper.get('[data-ui="agent-tooling.activate"]').attributes('disabled')).toBeDefined()
    wrapper.unmount()
  })

  it('keeps the listed activation and typed refusal when a change is rejected', async () => {
    ipc.setMcpServerActivation.mockRejectedValueOnce(toolingRefusal('serverActivationRejected'))
    const { wrapper, store } = panel()
    await flushPromises()
    await wrapper.get('[data-ui="agent-tooling.server-select"]').setValue(serverId)
    await wrapper.get('[data-ui="agent-tooling.activate"]').trigger('click')
    await flushPromises()
    expect(store.error?.refusal).toBe('serverActivationRejected')
    const published = useMessagesStore().items.filter(item => item.text === AGENT_TOOLING_REFUSAL_COPY.serverActivationRejected)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(wrapper.get('[data-ui="agent-tooling.activation-state"]').text()).toBe(copy.activationUnknown)
    expect(ipc.getToolingConfigurationStatus).toHaveBeenCalledTimes(1)
    wrapper.unmount()
  })

  it('renders injected text inert and excludes raw call arguments from the audit', async () => {
    const injected = '<img src=x onerror=alert(1)>'
    const call = { runId, fence: 1, sequence: 1, server: injected, tool: 'repository_status',
      decision: { denied: { source: 'userApproval' } }, argumentSha256: digestA, resultSha256: null,
      elapsedMs: 2, arguments: 'SECRET_ARGUMENT' } as ToolCallRecord
    ipc.previewRunToolGrant.mockResolvedValueOnce({ ...preview, server: injected })
    ipc.listRunToolCalls.mockResolvedValueOnce([call])
    const { wrapper } = panel()
    await flushPromises()
    expect(wrapper.text()).toContain(injected)
    expect(wrapper.find('img').exists()).toBe(false)
    expect(wrapper.html()).not.toContain('onerror=alert(1)>')
    expect(wrapper.get('[data-ui="agent-tooling.audit"]').text()).not.toContain('SECRET_ARGUMENT')
    expect(wrapper.get('[data-ui="agent-tooling.audit"]').text()).toContain(digestA)
    wrapper.unmount()
  })

  it('approves only selected policy allowed tools and never applies a proposal', async () => {
    const { wrapper } = panel()
    await flushPromises()
    await wrapper.get('input[aria-label="Commit proposal"]').setValue(true)
    await wrapper.get('[data-ui="agent-tooling.approve"]').trigger('click')
    await flushPromises()
    expect(ipc.approveRunToolGrant).toHaveBeenCalledWith(repositoryPath, runId, ['commit_proposal'])
    expect(wrapper.find('[data-ui="agent-tooling.proposals"] button').exists()).toBe(false)
    expect(wrapper.get('[data-ui="agent-tooling.proposals"]').text()).toContain(copy.proposalDetail)
    wrapper.unmount()
  })
})
