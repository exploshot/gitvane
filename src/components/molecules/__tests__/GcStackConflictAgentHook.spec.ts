import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcStackConflictAgentHook from '@/components/molecules/GcStackConflictAgentHook.vue'
import { STACK_CONFLICT_AGENT_POLL_MS } from '@/constants/stackConflictAgent'

const commands = vi.hoisted(() => ({
  conflictAgentAvailable: vi.fn(),
  getModelProviderSnapshot: vi.fn(),
  dispatchConflictAgent: vi.fn(),
  getAgentRun: vi.fn(),
  getConflictAgentProposal: vi.fn(),
  acceptConflictAgentProposal: vi.fn(),
}))

vi.mock('@/types/generated/bindings', () => ({ commands }))

const props = { repoPath: '/repo', operationId: 'operation-a', branchName: 'feature/a' }
const draft = {
  node: { stackId: 'stack-a', operationId: 'operation-a', branchName: 'feature/a' },
  resolutions: [{ path: 'src/lib.rs', choice: { kind: 'ours' } }],
}
const unavailable = {
  status: 'error',
  error: { code: 'conflict_agent_refused', refusal: { kind: 'conflictAgent', reason: 'unavailable' } },
}

async function mountReady() {
  const wrapper = mount(GcStackConflictAgentHook, { props })
  await flushPromises()
  return wrapper
}

async function produceDraft(wrapper: Awaited<ReturnType<typeof mountReady>>) {
  await wrapper.get('[data-stack-conflict-agent-start]').trigger('click')
  await flushPromises()
  await vi.advanceTimersByTimeAsync(STACK_CONFLICT_AGENT_POLL_MS)
  await flushPromises()
}

describe('GcStackConflictAgentHook', () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    vi.clearAllMocks()
    commands.conflictAgentAvailable.mockResolvedValue({ status: 'ok', data: true })
    commands.getModelProviderSnapshot.mockResolvedValue({
      status: 'ok',
      data: { accounts: [{ id: 'account-a', enabled: true, availability: 'ready', modelFamilies: ['codex'] }] },
    })
    commands.dispatchConflictAgent.mockResolvedValue({ status: 'ok', data: { runId: 'a'.repeat(32) } })
    commands.getAgentRun.mockResolvedValue({ status: 'ok', data: { state: 'completed' } })
    commands.getConflictAgentProposal.mockResolvedValue({ status: 'ok', data: draft })
    commands.acceptConflictAgentProposal.mockResolvedValue({ status: 'ok', data: null })
  })

  afterEach(() => vi.useRealTimers())

  it('hides the hook when isolation or a configured model profile is unavailable', async () => {
    commands.conflictAgentAvailable.mockResolvedValue({ status: 'ok', data: false })
    const unavailable = await mountReady()
    expect(unavailable.find('[data-stack-conflict-agent]').exists()).toBe(false)
    unavailable.unmount()

    commands.conflictAgentAvailable.mockResolvedValue({ status: 'ok', data: true })
    commands.getModelProviderSnapshot.mockResolvedValue({ status: 'ok', data: { accounts: [] } })
    const noProfile = await mountReady()
    expect(noProfile.find('[data-stack-conflict-agent]').exists()).toBe(false)
    noProfile.unmount()
  })

  it('shows a draft and applies it only after accept', async () => {
    const wrapper = await mountReady()
    await produceDraft(wrapper)
    expect(wrapper.find('[data-stack-conflict-agent-accept]').exists()).toBe(true)
    expect(commands.acceptConflictAgentProposal).not.toHaveBeenCalled()
    await wrapper.get('[data-stack-conflict-agent-accept]').trigger('click')
    await flushPromises()
    expect(commands.acceptConflictAgentProposal).toHaveBeenCalledWith(
      props.repoPath, props.operationId, props.branchName, 'a'.repeat(32), true,
    )
    expect(wrapper.emitted('applied')).toHaveLength(1)
    expect(wrapper.find('[data-stack-conflict-agent-start]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('rejects a draft without applying it', async () => {
    const wrapper = await mountReady()
    await produceDraft(wrapper)
    await wrapper.get('[data-stack-conflict-agent-reject]').trigger('click')
    expect(wrapper.find('[data-stack-conflict-agent-accept]').exists()).toBe(false)
    expect(commands.acceptConflictAgentProposal).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it('hides the hook when the repository vanishes before dispatch', async () => {
    commands.dispatchConflictAgent.mockResolvedValue(unavailable)
    const wrapper = await mountReady()
    await wrapper.get('[data-stack-conflict-agent-start]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-stack-conflict-agent]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('hides the hook when the repository vanishes before proposal retrieval', async () => {
    commands.getConflictAgentProposal.mockResolvedValue(unavailable)
    const wrapper = await mountReady()
    await produceDraft(wrapper)
    expect(wrapper.find('[data-stack-conflict-agent]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('hides the hook when the repository vanishes before acceptance', async () => {
    commands.acceptConflictAgentProposal.mockResolvedValue(unavailable)
    const wrapper = await mountReady()
    await produceDraft(wrapper)
    await wrapper.get('[data-stack-conflict-agent-accept]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-stack-conflict-agent]').exists()).toBe(false)
    expect(wrapper.emitted('applied')).toBeUndefined()
    wrapper.unmount()
  })
})
