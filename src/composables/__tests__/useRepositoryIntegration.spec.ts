import { effectScope, nextTick } from 'vue'
import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryIntegration } from '@/composables/useRepositoryIntegration'
import { useRepositoryStore } from '@/stores/repository'
import { useCherryPickStore } from '@/stores/cherryPick'

const commands = vi.hoisted(() => ({ cherryPickInProgress: vi.fn(), listBranchIntegrationSessions: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const FIRST_SHA = 'a'.repeat(40)
const SECOND_SHA = 'b'.repeat(40)

beforeEach(() => {
  vi.resetAllMocks()
  commands.cherryPickInProgress.mockResolvedValue({ status: 'ok', data: false })
  commands.listBranchIntegrationSessions.mockResolvedValue({ status: 'ok', data: [] })
})

describe('useRepositoryIntegration', () => {
  it('tracks commit comparison selection and clears it', () => {
    setActivePinia(createPinia())
    useRepositoryStore().selectedSha = FIRST_SHA
    const scope = effectScope()
    const state = scope.run(() => useRepositoryIntegration())
    expect(state).toBeDefined()
    if (state === undefined) throw new Error('Repository integration did not initialize')
    state.toggleCommitSha(SECOND_SHA)
    expect(state.compareSha.value).toBe(SECOND_SHA)
    state.clearComparison()
    expect(state.compareSha.value).toBeNull()
    scope.stop()
  })

  it('recovers a paused cherry-pick on load and rechecks a same-repository tab activation', async () => {
    setActivePinia(createPinia())
    const repository = useRepositoryStore()
    repository.registerTab('first')
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    repository.registerTab('second')
    repository.activateTab('second')
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    commands.cherryPickInProgress.mockResolvedValue({ status: 'ok', data: true })
    const scope = effectScope()
    const state = scope.run(() => useRepositoryIntegration())
    if (state === undefined) throw new Error('Repository integration did not initialize')
    await flushPromises()
    expect(commands.cherryPickInProgress).toHaveBeenCalledTimes(1)
    expect(state.operation.value?.kind).toBe('cherryPick')
    commands.cherryPickInProgress.mockResolvedValue({ status: 'ok', data: false })
    repository.activateTab('first')
    await nextTick()
    await flushPromises()
    expect(commands.cherryPickInProgress).toHaveBeenCalledTimes(2)
    expect(useCherryPickStore().sessionFor('/repo').inProgress).toBe(false)
    expect(state.operation.value).toBeNull()
    scope.stop()
  })
})
