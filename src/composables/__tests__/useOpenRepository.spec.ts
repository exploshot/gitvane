import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { REPOSITORY_COPY } from '@/constants/copy'

const { open } = vi.hoisted(() => ({ open: vi.fn() }))

vi.mock('@tauri-apps/plugin-dialog', () => ({ open }))

const { useOpenRepository } = await import('@/composables/useOpenRepository')
const { useRepositoryStore } = await import('@/stores/repository')
const { useShellStore } = await import('@/stores/shell')
const { useWorkspaceStore } = await import('@/stores/workspace')

beforeEach(() => {
  setActivePinia(createPinia())
  open.mockReset()
})

afterEach(() => {
  vi.restoreAllMocks()
})

describe('useOpenRepository', () => {
  it('loads the exact selected path and opens the repository view', async () => {
    const path = '/repositories/selected repo '
    open.mockResolvedValue(path)
    const load = vi.spyOn(useRepositoryStore(), 'loadRepository').mockResolvedValue()
    const shell = useShellStore()
    const setView = vi.spyOn(shell, 'setActiveView')
    const picker = useOpenRepository()

    await picker.openRepository()

    expect(open).toHaveBeenCalledTimes(1)
    expect(open).toHaveBeenCalledWith({ directory: true, multiple: false })
    expect(load).toHaveBeenCalledTimes(1)
    const tab = useWorkspaceStore().repositoryTabFor(path)
    expect(tab).not.toBeNull()
    expect(load).toHaveBeenCalledWith(path, tab?.id)
    expect(setView).toHaveBeenCalledTimes(1)
    expect(setView).toHaveBeenCalledWith('repository')
    expect(shell.activeView).toBe('repository')
    expect(picker.error.value).toBeNull()
    expect(picker.opening.value).toBe(false)
  })

  it('leaves the current repository and view unchanged on cancellation', async () => {
    open.mockResolvedValue(null)
    const repository = useRepositoryStore()
    repository.repoPath = '/existing'
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue()
    const shell = useShellStore()
    shell.setActiveView('agents')
    const setView = vi.spyOn(shell, 'setActiveView')
    const picker = useOpenRepository()

    await picker.openRepository()

    expect(open).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(0)
    expect(setView).toHaveBeenCalledTimes(0)
    expect(repository.repoPath).toBe('/existing')
    expect(shell.activeView).toBe('agents')
    expect(picker.error.value).toBeNull()
    expect(picker.opening.value).toBe(false)
  })

  it('reports a rejected dialog without loading or changing the view', async () => {
    const failure = new Error('Dialog unavailable')
    open.mockRejectedValue(failure)
    const load = vi.spyOn(useRepositoryStore(), 'loadRepository').mockResolvedValue()
    const setView = vi.spyOn(useShellStore(), 'setActiveView')
    const picker = useOpenRepository()

    await picker.openRepository()

    expect(open).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(0)
    expect(setView).toHaveBeenCalledTimes(0)
    expect(picker.error.value).toBe(failure.message)
    expect(picker.opening.value).toBe(false)
  })

  it('rejects an unexpected multiple-selection response', async () => {
    open.mockResolvedValue(['/first', '/second'])
    const load = vi.spyOn(useRepositoryStore(), 'loadRepository').mockResolvedValue()
    const setView = vi.spyOn(useShellStore(), 'setActiveView')
    const picker = useOpenRepository()

    await picker.openRepository()

    expect(open).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(0)
    expect(setView).toHaveBeenCalledTimes(0)
    expect(picker.error.value).toBe(REPOSITORY_COPY.invalidSelection)
  })

  it('allows only one picker while a dialog is pending', async () => {
    let cancel: (path: null) => void = () => { throw new Error('Dialog was not invoked') }
    open.mockImplementation(() => new Promise<null>((resolve) => { cancel = resolve }))
    const load = vi.spyOn(useRepositoryStore(), 'loadRepository').mockResolvedValue()
    const setView = vi.spyOn(useShellStore(), 'setActiveView')
    const picker = useOpenRepository()

    const pending = picker.openRepository()
    expect(picker.opening.value).toBe(true)
    await picker.openRepository()
    expect(open).toHaveBeenCalledTimes(1)
    cancel(null)
    await pending

    expect(load).toHaveBeenCalledTimes(0)
    expect(setView).toHaveBeenCalledTimes(0)
    expect(picker.opening.value).toBe(false)
  })

  it('shares the pending dialog guard between dashboard and topbar controls', async () => {
    let cancel: (path: null) => void = () => { throw new Error('Dialog was not invoked') }
    open.mockImplementation(() => new Promise<null>((resolve) => { cancel = resolve }))
    const dashboard = useOpenRepository()
    const topbar = useOpenRepository()
    const pending = dashboard.openRepository()
    expect(topbar.opening.value).toBe(true)
    await topbar.openRepository()
    expect(open).toHaveBeenCalledTimes(1)
    cancel(null)
    await pending
    expect(dashboard.opening.value).toBe(false)
    expect(topbar.opening.value).toBe(false)
  })
})
