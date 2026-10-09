import { nextTick } from 'vue'

import type { RepositoryPaletteAction, useShellStore } from '@/stores/shell'
import type { RepositorySurface } from '@/constants/repositoryView'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { useRepositoryStore } from '@/stores/repository'

type ShellStore = ReturnType<typeof useShellStore>
type RepositoryPaletteEvent = RepositoryPaletteAction | 'stash'
type RepositoryPaletteListener = (shell: ShellStore, kind: RepositoryPaletteEvent) => void

const listeners = new Set<RepositoryPaletteListener>()
const surfaces = new Map<ShellStore, (kind: RepositoryPaletteEvent) => boolean>()

export type RepositorySurfaceFailureCode = 'unavailable' | 'generationChanged' | 'navigationSuperseded'

export class RepositorySurfaceFailure extends Error {
  constructor(readonly code: RepositorySurfaceFailureCode) {
    super(code)
  }
}

export function registerRepositorySurface(shell: ShellStore, ready: (kind: RepositoryPaletteEvent) => boolean): () => void {
  surfaces.set(shell, ready)
  return () => { if (surfaces.get(shell) === ready) surfaces.delete(shell) }
}

export async function openRepositorySurface(shell: ShellStore, kind: RepositoryPaletteEvent, surface: RepositorySurface): Promise<void> {
  const repository = useRepositoryStore()
  const path = repository.repoPath
  const tabId = repository.activeTabId
  const generation = repository.loadGeneration
  if (path === null || repository.loadState !== 'ready') throw new RepositorySurfaceFailure('unavailable')
  shell.navigate({ view: 'repository', surface })
  const revision = shell.navigationRevision
  await nextTick()
  if (shell.navigationRevision !== revision || shell.activeView !== 'repository' || shell.repositorySurface !== surface) {
    throw new RepositorySurfaceFailure('navigationSuperseded')
  }
  if (repository.repoPath !== path || repository.activeTabId !== tabId || repository.loadGeneration !== generation) {
    throw new RepositorySurfaceFailure('generationChanged')
  }
  if (repository.loadState !== 'ready'
    || repository.error !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.error.code)
    || repository.refreshState === 'error' && repository.refreshError !== null
      && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.refreshError.code)
    || surfaces.get(shell)?.(kind) !== true) throw new RepositorySurfaceFailure('unavailable')
}

export function subscribeRepositoryPalette(listener: RepositoryPaletteListener): () => void {
  listeners.add(listener)
  return () => { listeners.delete(listener) }
}

export function emitRepositoryPalette(shell: ShellStore, kind: RepositoryPaletteEvent): void {
  for (const listener of listeners) listener(shell, kind)
}
