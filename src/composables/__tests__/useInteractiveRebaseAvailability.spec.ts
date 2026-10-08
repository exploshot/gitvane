import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, ref } from 'vue'

const commands = vi.hoisted(() => ({ getRebaseAvailability: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

import { useInteractiveRebaseAvailability } from '@/composables/useInteractiveRebaseAvailability'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { COMMIT_GRAPH_SHORT_SHA_LENGTH } from '@/constants/graph'
import { useRepositoryStore } from '@/stores/repository'
import type { BranchRef } from '@/types/generated/bindings'

const { unavailable } = CONTEXT_MENU_COPY
const REPO = '/repo'
const FROM_SHA = 'a'.repeat(40)
const HEAD_SHA = 'b'.repeat(40)
const MERGE_SHA = 'c'.repeat(40)
const HEAD_BRANCH: BranchRef = {
  name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null,
  targetSha: HEAD_SHA, isHead: true, upstream: null, ahead: 0, behind: 0,
}

function fixture(withHead = true) {
  setActivePinia(createPinia())
  const repository = useRepositoryStore()
  repository.repoPath = REPO
  if (withHead) repository.branches = [{ ...HEAD_BRANCH }]
  const sha = ref(FROM_SHA)
  const scope = effectScope()
  const consumer = scope.run(() => useInteractiveRebaseAvailability(sha))
  if (consumer === undefined) throw new Error('Failed to create rebase availability')
  return { consumer, repository, scope, sha }
}

beforeEach(() => {
  vi.resetAllMocks()
  commands.getRebaseAvailability.mockResolvedValue({ status: 'ok', data: { kind: 'available' } })
})
afterEach(() => { vi.restoreAllMocks() })

describe('useInteractiveRebaseAvailability', () => {
  it('starts disabled until the backend answers', () => {
    const state = fixture()
    expect(state.consumer.reason.value).toBe(unavailable.rebaseChecking)
    state.scope.stop()
  })

  it('clears the reason when the range has no merge commit', async () => {
    const state = fixture()
    await state.consumer.check()
    expect(commands.getRebaseAvailability).toHaveBeenCalledTimes(1)
    expect(commands.getRebaseAvailability).toHaveBeenCalledWith(REPO, FROM_SHA, HEAD_SHA)
    expect(state.consumer.reason.value).toBeNull()
    state.scope.stop()
  })

  it('names the blocking merge commit', async () => {
    commands.getRebaseAvailability.mockResolvedValue({
      status: 'ok', data: { kind: 'blockedByMergeCommit', mergeOid: MERGE_SHA },
    })
    const state = fixture()
    await state.consumer.check()
    expect(state.consumer.reason.value).toBe(
      unavailable.rebaseRangeContainsMerge(MERGE_SHA.slice(0, COMMIT_GRAPH_SHORT_SHA_LENGTH)),
    )
    state.scope.stop()
  })

  it('keeps an unknown successful availability kind disabled', async () => {
    commands.getRebaseAvailability.mockResolvedValue({
      status: 'ok', data: { kind: 'futureAvailabilityKind' },
    })
    const state = fixture()
    await state.consumer.check()
    expect(state.consumer.reason.value).toBe(unavailable.rebaseAvailabilityUnknown)
    state.scope.stop()
  })

  it('reports the backend message, then the fallback copy, for failures', async () => {
    const state = fixture()
    commands.getRebaseAvailability.mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'boom' } })
    await state.consumer.check()
    expect(state.consumer.reason.value).toBe('boom')
    commands.getRebaseAvailability.mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: '' } })
    await state.consumer.check()
    expect(state.consumer.reason.value).toBe(unavailable.rebaseCheckFailed)
    commands.getRebaseAvailability.mockRejectedValueOnce('opaque')
    await state.consumer.check()
    expect(state.consumer.reason.value).toBe(unavailable.rebaseCheckFailed)
    state.scope.stop()
  })

  it('does not call the backend without a repository or a head commit', async () => {
    const noHead = fixture(false)
    await noHead.consumer.check()
    expect(noHead.consumer.reason.value).toBe(unavailable.rebaseRequiresHead)
    noHead.repository.repoPath = null
    await noHead.consumer.check()
    expect(noHead.consumer.reason.value).toBe(unavailable.rebaseRequiresRepository)
    expect(commands.getRebaseAvailability).not.toHaveBeenCalled()
    noHead.scope.stop()
  })

  it('ignores an answer that arrives after the menu closed', async () => {
    let finish!: (value: unknown) => void
    commands.getRebaseAvailability.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const state = fixture()
    const pending = state.consumer.check()
    state.consumer.close()
    finish({ status: 'ok', data: { kind: 'available' } })
    await pending
    expect(commands.getRebaseAvailability).toHaveBeenCalledTimes(1)
    expect(state.consumer.reason.value).toBe(unavailable.rebaseChecking)
    state.scope.stop()
  })
})
