import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, ref } from 'vue'

const commands = vi.hoisted(() => ({ checkStartPullRequest: vi.fn(), startPullRequestInBrowser: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

import { useStartPullRequest } from '@/composables/useStartPullRequest'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { useProvidersStore } from '@/stores/providers'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import type { BranchRef } from '@/types/generated/bindings'

const REMOTE_BRANCH: BranchRef = {
  name: 'origin/topic', fullName: 'refs/remotes/origin/topic', kind: 'remoteBranch', remoteName: 'origin',
  targetSha: 'a'.repeat(40), isHead: false, upstream: null, ahead: 0, behind: 0,
}

function fixture() {
  setActivePinia(createPinia())
  const repository = useRepositoryStore()
  repository.repoPath = '/repo'
  const providers = useProvidersStore()
  providers.accounts = [{
    connectionId: 'github|one', kind: 'gitHub', deployment: 'cloud', accountId: 'one', login: 'ada',
    apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null,
    providerAccountId: 'provider-account:one',
  }]
  const selected = ref<BranchRef | null>({ ...REMOTE_BRANCH })
  const scope = effectScope()
  const consumer = scope.run(() => useStartPullRequest(selected))
  if (consumer === undefined) throw new Error('Failed to create pull request action')
  return { consumer, scope, selected }
}

async function settle(): Promise<void> {
  await nextTick()
  await nextTick()
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  commands.checkStartPullRequest.mockResolvedValue({ status: 'ok', data: null })
})

afterEach(() => { vi.restoreAllMocks() })

describe('useStartPullRequest', () => {
  it('does not publish a start refusal after its scope is disposed', async () => {
    let finishStart: ((result: unknown) => void) | undefined
    commands.startPullRequestInBrowser.mockReturnValueOnce(new Promise(resolve => { finishStart = resolve }))
    const state = fixture()
    await state.consumer.check()
    const opening = state.consumer.open()
    state.scope.stop()
    finishStart?.({ status: 'error', error: { code: 'pull_request_start_refused', message: 'Late refusal' } })
    await opening
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each(['response', 'rejection'] as const)(
    'ignores a stale browser start %s after the selected branch changes',
    async failureMode => {
      let finishStart: ((result: unknown) => void) | undefined
      const pending = new Promise<unknown>((resolve, reject) => {
        finishStart = result => failureMode === 'response' ? resolve(result) : reject(new Error('Old branch failure'))
      })
      commands.startPullRequestInBrowser.mockReturnValueOnce(pending)
      const state = fixture()
      await state.consumer.check()
      const opening = state.consumer.open()
      await settle()
      state.selected.value = { ...REMOTE_BRANCH, targetSha: 'b'.repeat(40) }
      await settle()
      finishStart?.({ status: 'error', error: {
        code: 'pull_request_start_refused', message: 'Old branch failure',
        refusal: { kind: 'pullRequestStart', reason: 'defaultBranch' },
      } })
      await opening

      expect(state.consumer.reason.value).toBe(CONTEXT_MENU_COPY.unavailable.staleRemoteBranch)
      expect(useMessagesStore().items).toHaveLength(0)
      state.scope.stop()
    },
  )
})
