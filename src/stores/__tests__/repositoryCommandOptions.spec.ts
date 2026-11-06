import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { isRepositoryCommandOptions, useRepositoryCommandOptionsStore } from '@/stores/repositoryCommandOptions'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { DEFAULT_REPOSITORY_COMMAND_OPTIONS, mockRepositoryCommandOptions } from '@/tests/support/repositoryCommandOptions'
import type { RepositoryCommandOptions } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getRepositoryCommandOptions: vi.fn(), setRepositoryCommandOptions: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const always = () => true
const stored: RepositoryCommandOptions = { ...DEFAULT_REPOSITORY_COMMAND_OPTIONS, fetchRemote: 'upstream', pullPolicy: 'merge' }

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  mockRepositoryCommandOptions(commands, stored)
})

describe('repository command options store', () => {
  it('validates the stored shape', () => {
    expect(isRepositoryCommandOptions(stored)).toBe(true)
    expect(isRepositoryCommandOptions({ ...stored, pullPolicy: 'squash' })).toBe(false)
    expect(isRepositoryCommandOptions({ ...stored, fetchPrune: 'yes' })).toBe(false)
    expect(isRepositoryCommandOptions(null)).toBe(false)
  })

  it('loads once per repository and serves the cached value afterwards', async () => {
    const store = useRepositoryCommandOptionsStore()
    expect(await store.load('/repo', always)).toEqual(stored)
    expect(await store.load('/repo', always)).toEqual(stored)
    expect(commands.getRepositoryCommandOptions).toHaveBeenCalledTimes(1)
    await store.load('/other', always)
    expect(commands.getRepositoryCommandOptions).toHaveBeenCalledTimes(2)
  })

  it('keeps options separate per repository after a save', async () => {
    const store = useRepositoryCommandOptionsStore()
    const edited = { ...stored, pushRemote: 'origin' }
    expect(await store.save('/repo', edited, always, vi.fn())).toBe(true)
    expect(commands.setRepositoryCommandOptions).toHaveBeenCalledWith('/repo', edited)
    expect(store.byPath['/repo']).toEqual(edited)
    expect(store.byPath['/other']).toBeUndefined()
  })

  it('records a load failure in the background tasks and returns null', async () => {
    commands.getRepositoryCommandOptions.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'broken' } })
    const store = useRepositoryCommandOptionsStore()
    expect(await store.load('/repo', always)).toBeNull()
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(store.byPath['/repo']).toBeUndefined()
  })

  it('records a save failure in the background tasks and keeps the previous value', async () => {
    commands.setRepositoryCommandOptions.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'broken' } })
    const store = useRepositoryCommandOptionsStore()
    await store.load('/repo', always)
    expect(await store.save('/repo', { ...stored, fetchPrune: true }, always, vi.fn())).toBe(false)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(store.byPath['/repo']).toEqual(stored)
  })

  it('records a transient-busy save failure instead of dropping it', async () => {
    commands.setRepositoryCommandOptions.mockResolvedValue({ status: 'error', error: { code: 'busy', message: 'busy' } })
    const store = useRepositoryCommandOptionsStore()
    await store.load('/repo', always)
    expect(await store.save('/repo', { ...stored, fetchPrune: true }, always, vi.fn())).toBe(false)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
  })
})
