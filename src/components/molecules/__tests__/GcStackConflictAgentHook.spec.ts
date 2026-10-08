import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcStackConflictAgentHook from '@/components/molecules/GcStackConflictAgentHook.vue'
import { STACK_CONFLICT_AGENT_POLL_MS } from '@/constants/stackConflictAgent'

const commands = vi.hoisted(() => ({
  conflictAgentAvailable: vi.fn(),
  dispatchConflictAgent: vi.fn(),
  getAgentRun: vi.fn(),
  getConflictAgentProposal: vi.fn(),
  getConflictAgentDraft: vi.fn(),
  acceptConflictAgentProposal: vi.fn(),
  discardConflictAgentProposal: vi.fn(),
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
    commands.conflictAgentAvailable.mockResolvedValue({
      status: 'ok', data: { accountId: 'account-a', modelId: 'codex' },
    })
    commands.dispatchConflictAgent.mockResolvedValue({ status: 'ok', data: { runId: 'a'.repeat(32) } })
    commands.getAgentRun.mockResolvedValue({ status: 'ok', data: { state: 'completed' } })
    commands.getConflictAgentProposal.mockResolvedValue({ status: 'ok', data: draft })
    commands.getConflictAgentDraft.mockResolvedValue({ status: 'ok', data: null })
    commands.acceptConflictAgentProposal.mockResolvedValue({ status: 'ok', data: null })
    commands.discardConflictAgentProposal.mockResolvedValue({ status: 'ok', data: null })
  })

  afterEach(() => vi.useRealTimers())

  it('conflict_agent_hook_hidden_when_runtime_unavailable', async () => {
    commands.conflictAgentAvailable.mockResolvedValue({ status: 'ok', data: null })
    const unavailable = await mountReady()
    expect(unavailable.find('[data-stack-conflict-agent]').exists()).toBe(false)
    unavailable.unmount()

    commands.conflictAgentAvailable.mockResolvedValue({ status: 'ok', data: null })
    const noProfile = await mountReady()
    expect(noProfile.find('[data-stack-conflict-agent]').exists()).toBe(false)
    noProfile.unmount()
  })

  it('dispatches the eligible conflict lane selected by IPC', async () => {
    commands.conflictAgentAvailable.mockResolvedValue({
      status: 'ok', data: { accountId: 'account-b', modelId: 'claude' },
    })
    const wrapper = await mountReady()
    await wrapper.get('[data-stack-conflict-agent-start]').trigger('click')
    await flushPromises()
    expect(commands.dispatchConflictAgent).toHaveBeenCalledWith(
      { repoPath: props.repoPath, operationId: props.operationId, branchName: props.branchName }, 'account-b', 'claude',
    )
    wrapper.unmount()
  })

  it('shows a draft and applies it only after accept', async () => {
    const wrapper = await mountReady()
    await produceDraft(wrapper)
    expect(wrapper.find('[data-stack-conflict-agent-accept]').exists()).toBe(true)
    expect(commands.acceptConflictAgentProposal).not.toHaveBeenCalled()
    await wrapper.get('[data-stack-conflict-agent-accept]').trigger('click')
    await flushPromises()
    expect(commands.acceptConflictAgentProposal).toHaveBeenCalledWith(
      { repoPath: props.repoPath, operationId: props.operationId, branchName: props.branchName }, 'a'.repeat(32), true,
    )
    expect(wrapper.emitted('applied')).toHaveLength(1)
    expect(wrapper.find('[data-stack-conflict-agent-start]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('rejects a draft without applying it', async () => {
    const wrapper = await mountReady()
    await produceDraft(wrapper)
    await wrapper.get('[data-stack-conflict-agent-reject]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-stack-conflict-agent-accept]').exists()).toBe(false)
    expect(commands.acceptConflictAgentProposal).not.toHaveBeenCalled()
    expect(commands.discardConflictAgentProposal).toHaveBeenCalledWith(
      props.repoPath, props.operationId, props.branchName, 'a'.repeat(32),
    )
    wrapper.unmount()
  })

  it('restores a stored proposal draft after the hook remounts', async () => {
    commands.getConflictAgentDraft.mockResolvedValue({
      status: 'ok', data: { runId: 'a'.repeat(32), proposal: draft },
    })
    const wrapper = await mountReady()
    expect(wrapper.find('[data-stack-conflict-agent-accept]').exists()).toBe(true)
    expect(commands.dispatchConflictAgent).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it('restores and accepts a saved proposal without an eligible conflict lane', async () => {
    commands.conflictAgentAvailable.mockResolvedValue({ status: 'ok', data: null })
    commands.getConflictAgentDraft.mockResolvedValue({
      status: 'ok', data: { runId: 'a'.repeat(32), proposal: draft },
    })
    const wrapper = await mountReady()
    expect(commands.getConflictAgentDraft).toHaveBeenCalledWith(
      props.repoPath, props.operationId, props.branchName,
    )
    expect(wrapper.find('[data-stack-conflict-agent-start]').exists()).toBe(false)
    expect(wrapper.find('[data-stack-conflict-agent-accept]').exists()).toBe(true)
    await wrapper.get('[data-stack-conflict-agent-accept]').trigger('click')
    await flushPromises()
    expect(commands.acceptConflictAgentProposal).toHaveBeenCalledWith(
      { repoPath: props.repoPath, operationId: props.operationId, branchName: props.branchName }, 'a'.repeat(32), true,
    )
    expect(commands.dispatchConflictAgent).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it('resumes a dispatched run after remount before its proposal is saved', async () => {
    const first = await mountReady()
    await first.get('[data-stack-conflict-agent-start]').trigger('click')
    await flushPromises()
    first.unmount()

    commands.getConflictAgentDraft.mockResolvedValue({
      status: 'ok', data: { runId: 'a'.repeat(32), proposal: null },
    })
    const remounted = await mountReady()
    expect(commands.getAgentRun).toHaveBeenCalledWith('a'.repeat(32))
    expect(commands.getConflictAgentProposal).toHaveBeenCalledWith(
      { repoPath: props.repoPath, operationId: props.operationId, branchName: props.branchName }, 'a'.repeat(32),
    )
    expect(remounted.find('[data-stack-conflict-agent-accept]').exists()).toBe(true)
    remounted.unmount()
  })

  it('resumes a saved run without an eligible conflict lane', async () => {
    commands.conflictAgentAvailable.mockResolvedValue({ status: 'ok', data: null })
    commands.getConflictAgentDraft.mockResolvedValue({
      status: 'ok', data: { runId: 'a'.repeat(32), proposal: null },
    })
    const wrapper = await mountReady()
    expect(commands.getAgentRun).toHaveBeenCalledWith('a'.repeat(32))
    expect(commands.getConflictAgentProposal).toHaveBeenCalledWith(
      { repoPath: props.repoPath, operationId: props.operationId, branchName: props.branchName }, 'a'.repeat(32),
    )
    expect(wrapper.find('[data-stack-conflict-agent-accept]').exists()).toBe(true)
    expect(commands.dispatchConflictAgent).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it('hides the hook when the paused worktree vanishes before draft retrieval', async () => {
    commands.getConflictAgentDraft.mockResolvedValue(unavailable)
    const wrapper = await mountReady()
    expect(wrapper.find('[data-stack-conflict-agent]').exists()).toBe(false)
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
