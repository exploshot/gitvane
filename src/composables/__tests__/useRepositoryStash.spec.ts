import { computed, effectScope, ref } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { describe, expect, it } from 'vitest'

import { useRepositoryStash } from '@/composables/useRepositoryStash'
import type { useSubmodules } from '@/composables/useSubmodules'
import type { useWorktreeInspection } from '@/composables/useWorktreeInspection'

describe('useRepositoryStash', () => {
  it('does not open a stash preview without a repository', () => {
    setActivePinia(createPinia())
    const scope = effectScope()
    const state = scope.run(() => useRepositoryStash(
      { close: () => undefined } as ReturnType<typeof useWorktreeInspection>,
      { clearInspection: () => undefined } as ReturnType<typeof useSubmodules>,
      ref(false),
      computed(() => false),
    ))
    expect(state).toBeDefined()
    if (state === undefined) throw new Error('Repository stash did not initialize')
    state.selectStash('a'.repeat(40), 'b'.repeat(40), null)
    expect(state.activeStashPreview.value).toBeNull()
    scope.stop()
  })
})
