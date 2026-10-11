import { effectScope, ref } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { describe, expect, it, vi } from 'vitest'

import { useRepositoryStatusTasks } from '@/composables/useRepositoryStatusTasks'
import { useSubmodules } from '@/composables/useSubmodules'
import { useWorktreeInspection } from '@/composables/useWorktreeInspection'

const backgroundStatus = vi.hoisted(() => vi.fn())
vi.mock('@/composables/useBackgroundStatusTask', () => ({ useBackgroundStatusTask: backgroundStatus }))

describe('useRepositoryStatusTasks', () => {
  it('registers inspection and submodule progress sources', () => {
    setActivePinia(createPinia())
    backgroundStatus.mockClear()
    const scope = effectScope()
    scope.run(() => useRepositoryStatusTasks(useWorktreeInspection(), useSubmodules(), ref(false)))
    expect(backgroundStatus).toHaveBeenCalledTimes(5)
    const subjects = backgroundStatus.mock.calls.map(([task]) => task.subject())
    expect(subjects.length).toBeGreaterThan(0)
    expect(new Set(subjects).size).toBeGreaterThan(1)
    scope.stop()
  })
})
