import { nextTick, ref } from 'vue'

import type { RepositoryPaletteAction, useShellStore } from '@/stores/shell'
import type { RepositorySurface } from '@/constants/repositoryView'
import type { RepositoryCommandKind } from '@/constants/repositoryCommands'
import { REBASE_MODE_SURFACE } from '@/constants/repositoryHeader'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { useRepositoryStore } from '@/stores/repository'
import { useStashStore } from '@/stores/stash'

type ShellStore = ReturnType<typeof useShellStore>
type RepositoryPaletteEvent = RepositoryPaletteAction | 'stash'
type RepositoryPaletteListener = (shell: ShellStore, kind: RepositoryPaletteEvent) => void

const listeners = new Set<RepositoryPaletteListener>()
const surfaces = new Map<ShellStore, (kind: RepositoryPaletteEvent) => boolean>()
const commandAvailability = new Map<ShellStore, (kind: RepositoryCommandKind) => RepositoryActionUnavailability>()
const availabilityRevision = ref(0)

export type RepositoryActionUnavailability = 'busy' | 'unavailable' | 'stashSavePending' | null
export type RepositoryAvailabilityAction = RepositoryCommandKind | 'stash' | 'historyPurge'

export function registerRepositoryCommandAvailability(
  shell: ShellStore, availability: (kind: RepositoryCommandKind) => RepositoryActionUnavailability,
): () => void {
  commandAvailability.set(shell, availability)
  availabilityRevision.value += 1
  return () => {
    if (commandAvailability.get(shell) !== availability) return
    commandAvailability.delete(shell)
    availabilityRevision.value += 1
  }
}

export function repositoryActionUnavailability(shell: ShellStore, kind: RepositoryAvailabilityAction): RepositoryActionUnavailability {
  void availabilityRevision.value
  const repository = useRepositoryStore()
  const path = repository.repoPath
  if (path === null || repository.loadState !== 'ready' || shell.repositorySurface === REBASE_MODE_SURFACE
    || repository.error !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.error.code)
    || repository.refreshState === 'error' && repository.refreshError !== null
      && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.refreshError.code)) return 'unavailable'
  if (kind === 'stash' && useStashStore().stateFor(path).savePending) return 'stashSavePending'
  if (shell.activeView === 'repository' && kind !== 'historyPurge' && commandAvailability.get(shell) === undefined
    && (kind === 'commit' || surfaces.get(shell)?.(kind) !== true)) return 'unavailable'
  if (kind !== 'stash' && kind !== 'historyPurge') {
    const mountedAvailability = commandAvailability.get(shell)
    if (mountedAvailability !== undefined) return mountedAvailability(kind)
  }
  if (repository.branchCheckoutPending || repository.worktreeMutationPending
    || Object.values(repository.stagingPending).some(Boolean)) return 'busy'
  return null
}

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
