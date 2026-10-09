import type { RepositoryPaletteAction, useShellStore } from '@/stores/shell'

type ShellStore = ReturnType<typeof useShellStore>
type RepositoryPaletteEvent = RepositoryPaletteAction | 'stash'
type RepositoryPaletteListener = (shell: ShellStore, kind: RepositoryPaletteEvent) => void

const listeners = new Set<RepositoryPaletteListener>()

export function subscribeRepositoryPalette(listener: RepositoryPaletteListener): () => void {
  listeners.add(listener)
  return () => { listeners.delete(listener) }
}

export function emitRepositoryPalette(shell: ShellStore, kind: RepositoryPaletteEvent): void {
  for (const listener of listeners) listener(shell, kind)
}
