import { defineStore } from 'pinia'

import type { ShellView } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'

interface ShellState {
  activeView: ShellView
}

export const useShellStore = defineStore('shell', {
  state: (): ShellState => ({
    activeView: 'home',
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
