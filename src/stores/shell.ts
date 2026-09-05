import { defineStore } from 'pinia'

import type { RepositorySurface } from '@/constants/repositoryView'
import type { ShellView } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'

interface ShellState {
  activeView: ShellView
  repositorySurface: RepositorySurface
  managingWorktrees: boolean
  repositoryPickerOpen: boolean
}

export const useShellStore = defineStore('shell', {
  state: (): ShellState => ({
    activeView: 'home',
    repositorySurface: 'graph',
    managingWorktrees: false,
    repositoryPickerOpen: false,
  }),
  getters: {
    repositoryOpen(): boolean {
      return useRepositoryStore().repoPath !== null
    },
  },
  actions: {
    setActiveView(view: ShellView): void {
      this.activeView = view
    },
  },
})
