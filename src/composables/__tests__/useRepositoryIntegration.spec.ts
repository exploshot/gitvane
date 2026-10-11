import { effectScope } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { describe, expect, it } from 'vitest'

import { useRepositoryIntegration } from '@/composables/useRepositoryIntegration'
import { useRepositoryStore } from '@/stores/repository'

const FIRST_SHA = 'a'.repeat(40)
const SECOND_SHA = 'b'.repeat(40)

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
})
