import { shortOid } from '@/constants/oid'
import { ref } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import { useCommitActions } from '@/composables/commitActions'
import { HISTORY_ACTION_COPY } from '@/constants/historyActions'
import { useMessagesStore } from '@/stores/messages'
import type { RebaseExecution } from '@/types/generated/bindings'

const { commands } = vi.hoisted(() => ({ commands: {
  addDetachedWorktree: vi.fn(),
  applyHistoryEdit: vi.fn(),
  checkoutCommit: vi.fn(),
} }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const path = '/commit-actions-test'

const completed: RebaseExecution = { sequencerHeadOid: 'replayed', appliedStepCount: 1, pause: null }
const paused: RebaseExecution = {
  sequencerHeadOid: 'replayed', appliedStepCount: 1,
  pause: { sequencerPath: '/sequencer', editCommitOid: 'conflictedcommit', nextStepIndex: 2 },
}

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
})

describe('useCommitActions dropCommit', () => {
  it('publishes a missing repository refusal once through the operation store', async () => {
    const refresh = vi.fn().mockResolvedValue(undefined)
    const actions = useCommitActions(ref(null), refresh)

    expect(await actions.dropCommit('dropped-sha')).toBe(false)
    expect(actions.error.value).toBe(HISTORY_ACTION_COPY.refusals.noRepository)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.text).toBe(HISTORY_ACTION_COPY.refusals.noRepository)
    expect(useMessagesStore().items[0]?.count).toBe(1)
    expect(commands.applyHistoryEdit).not.toHaveBeenCalled()
  })

  it('reports the drop as succeeded when the rebase replay completes', async () => {
    commands.applyHistoryEdit.mockResolvedValue({ status: 'ok', data: completed })
    const refresh = vi.fn().mockResolvedValue(undefined)
    const actions = useCommitActions(ref(path), refresh)

    const outcome = await actions.dropCommit('dropped-sha')

    expect(outcome).toBe(true)
    expect(useMessagesStore().items.find(item => item.text === HISTORY_ACTION_COPY.outcomes.dropped)?.severity).toBe('info')
    expect(actions.error.value).toBeNull()
    expect(useMessagesStore().items.filter(item => item.text === HISTORY_ACTION_COPY.outcomes.dropped)).toHaveLength(1)
  })

  it('surfaces the pause instead of a success message when the rebase replay pauses on conflict', async () => {
    commands.applyHistoryEdit.mockResolvedValue({ status: 'ok', data: paused })
    const refresh = vi.fn().mockResolvedValue(undefined)
    const actions = useCommitActions(ref(path), refresh)

    await actions.dropCommit('dropped-sha')

    expect(useMessagesStore().items.at(-1)?.text).toBe(HISTORY_ACTION_COPY.outcomes.historyEditPaused(shortOid('conflictedcommit', 'compact')))
    expect(useMessagesStore().items.some(item => item.text === HISTORY_ACTION_COPY.outcomes.dropped)).toBe(false)
  })
})

describe('useCommitActions checkoutCommit', () => {
  it('refreshes after a post-checkout hook failure and reports the hook error', async () => {
    const hookError = { code: 'worktree', message: 'post-checkout hook failed' }
    commands.checkoutCommit.mockResolvedValue({ status: 'error', error: hookError })
    const refresh = vi.fn().mockResolvedValue(undefined)
    const actions = useCommitActions(ref(path), refresh)

    expect(await actions.checkoutCommit('checked-out-sha')).toBe(false)
    expect(refresh).toHaveBeenCalledOnce()
    expect(actions.error.value).toBe(hookError.message)
    expect(useMessagesStore().items.some(item => item.severity === 'info')).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === hookError.message)).toHaveLength(1)
  })

  it('reports a hook failure once when its recovery refresh also fails', async () => {
    const hookError = { code: 'worktree', message: 'post-checkout hook failed' }
    commands.checkoutCommit.mockResolvedValue({ status: 'error', error: hookError })
    const refresh = vi.fn().mockRejectedValue(new Error('refresh failed'))
    const actions = useCommitActions(ref(path), refresh)

    expect(await actions.checkoutCommit('checked-out-sha')).toBe(false)
    const published = useMessagesStore().items.filter(item => item.text === hookError.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })
})

describe('useCommitActions createWorktreeAt', () => {
  it('refreshes after a post-checkout hook failure and reports the hook error', async () => {
    const hookError = { code: 'worktree', message: 'post-checkout hook failed' }
    commands.addDetachedWorktree.mockResolvedValue({ status: 'error', error: hookError })
    const refresh = vi.fn().mockResolvedValue(undefined)
    const actions = useCommitActions(ref(path), refresh)

    expect(await actions.createWorktreeAt('detached', '/detached', 'checked-out-sha')).toBe(false)
    expect(commands.addDetachedWorktree).toHaveBeenCalledWith(path, 'detached', '/detached', 'checked-out-sha')
    expect(refresh).toHaveBeenCalledOnce()
    expect(actions.error.value).toBe(hookError.message)
    expect(useMessagesStore().items.some(item => item.severity === 'info')).toBe(false)
  })

  it('refreshes after rollback fails so a remaining worktree registration is visible', async () => {
    const rollbackError = { code: 'worktree_rollback_failed', message: 'Worktree cleanup failed' }
    commands.addDetachedWorktree.mockResolvedValue({ status: 'error', error: rollbackError })
    const refresh = vi.fn().mockResolvedValue(undefined)
    const actions = useCommitActions(ref(path), refresh)

    expect(await actions.createWorktreeAt('detached', '/detached', 'checked-out-sha')).toBe(false)
    expect(refresh).toHaveBeenCalledOnce()
    expect(actions.error.value).toBe(rollbackError.message)
    expect(useMessagesStore().items.some(item => item.severity === 'info')).toBe(false)
  })
})
