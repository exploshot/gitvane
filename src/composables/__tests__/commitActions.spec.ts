import { ref } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useCommitActions } from '@/composables/commitActions'
import { shortOid } from '@/constants/destructiveConfirmation'
import { HISTORY_ACTION_COPY } from '@/constants/historyActions'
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
})

describe('useCommitActions dropCommit', () => {
  it('reports the drop as succeeded when the rebase replay completes', async () => {
    commands.applyHistoryEdit.mockResolvedValue({ status: 'ok', data: completed })
    const refresh = vi.fn().mockResolvedValue(undefined)
    const actions = useCommitActions(ref(path), refresh)

    const outcome = await actions.dropCommit('dropped-sha')

    expect(outcome).toBe(true)
    expect(actions.notice.value).toBe(HISTORY_ACTION_COPY.outcomes.dropped)
    expect(actions.error.value).toBeNull()
  })

  it('surfaces the pause instead of a success message when the rebase replay pauses on conflict', async () => {
    commands.applyHistoryEdit.mockResolvedValue({ status: 'ok', data: paused })
    const refresh = vi.fn().mockResolvedValue(undefined)
    const actions = useCommitActions(ref(path), refresh)

    await actions.dropCommit('dropped-sha')

    expect(actions.notice.value).toBe(HISTORY_ACTION_COPY.outcomes.historyEditPaused(shortOid('conflictedcommit')))
    expect(actions.notice.value).not.toBe(HISTORY_ACTION_COPY.outcomes.dropped)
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
    expect(actions.notice.value).toBeNull()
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
    expect(actions.notice.value).toBeNull()
  })

  it('refreshes after rollback fails so a remaining worktree registration is visible', async () => {
    const rollbackError = { code: 'worktree_rollback_failed', message: 'Worktree cleanup failed' }
    commands.addDetachedWorktree.mockResolvedValue({ status: 'error', error: rollbackError })
    const refresh = vi.fn().mockResolvedValue(undefined)
    const actions = useCommitActions(ref(path), refresh)

    expect(await actions.createWorktreeAt('detached', '/detached', 'checked-out-sha')).toBe(false)
    expect(refresh).toHaveBeenCalledOnce()
    expect(actions.error.value).toBe(rollbackError.message)
    expect(actions.notice.value).toBeNull()
  })
})
