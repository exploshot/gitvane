import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

beforeEach(() => { setActivePinia(createPinia()) })
afterEach(() => { vi.restoreAllMocks() })

describe('useRepositoryNavigation', () => {
  it('resumes the current repository without resetting its commit, file or tool selection', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo', loadState: 'ready', selectedSha: 'commit', selectedPath: 'src/file.ts' })
    const shell = useShellStore()
    shell.repositorySurface = 'rebase'
    shell.managingWorktrees = true
    const load = vi.spyOn(repository, 'loadRepository')

    await useRepositoryNavigation().openPath('/repo')

    expect(load).not.toHaveBeenCalled()
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.managingWorktrees).toBe(true)
    expect(repository.selectedSha).toBe('commit')
    expect(repository.selectedPath).toBe('src/file.ts')
  })

  it('loads a different exact path and resets repository-specific tools', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/old', loadState: 'ready' })
    const shell = useShellStore()
    shell.repositorySurface = 'conflicts'
    shell.managingWorktrees = true
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue()

    await useRepositoryNavigation().openPath('/new repo ')

    expect(load).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledWith('/new repo ')
    expect(shell.repositorySurface).toBe('graph')
    expect(shell.managingWorktrees).toBe(false)
  })

  it('does not start competing loads or change views while loading', async () => {
    const repository = useRepositoryStore()
    repository.loadState = 'loading'
    const load = vi.spyOn(repository, 'loadRepository')
    await useRepositoryNavigation().openPath('/another')
    expect(load).not.toHaveBeenCalled()
    expect(useShellStore().activeView).toBe('home')
  })

  it('retries a failed current path and retains the error surface on failure', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/missing', loadState: 'error', error: { code: 'repo', message: 'Repository unavailable' } })
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue()
    await useRepositoryNavigation().openPath('/missing')
    expect(load).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledWith('/missing')
    expect(repository.loadState).toBe('error')
    expect(repository.error?.message).toBe('Repository unavailable')
    expect(useShellStore().activeView).toBe('repository')
  })

  it('does not redirect back when a user leaves during an outstanding load', async () => {
    const repository = useRepositoryStore()
    let complete: () => void = () => { throw new Error('Load not started') }
    vi.spyOn(repository, 'loadRepository').mockImplementation(() => new Promise<void>((resolve) => { complete = resolve }))
    const pending = useRepositoryNavigation().openPath('/repo')
    const shell = useShellStore()
    shell.setActiveView('home')
    complete()
    await pending
    expect(shell.activeView).toBe('home')
  })
})
