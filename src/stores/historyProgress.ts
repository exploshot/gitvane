import { defineStore } from 'pinia'

interface HistoryProgress {
  owner: symbol
  indexedCount: number
  totalCount: number | null
  isComplete: boolean
  failed: boolean
}

export const useHistoryProgressStore = defineStore('historyProgress', {
  state: () => ({ repositories: {} as Record<string, HistoryProgress> }),
  actions: {
    claim(path: string, owner: symbol): void {
      this.repositories[path] = { owner, indexedCount: 0, totalCount: null, isComplete: false, failed: false }
    },
    update(path: string, owner: symbol, indexedCount: number, totalCount: number | null, isComplete: boolean): void {
      if (this.repositories[path]?.owner !== owner) return
      this.repositories[path] = { owner, indexedCount, totalCount, isComplete, failed: false }
    },
    fail(path: string, owner: symbol): void {
      const progress = this.repositories[path]
      if (progress?.owner === owner) progress.failed = true
    },
    release(path: string, owner: symbol): void {
      if (this.repositories[path]?.owner === owner) delete this.repositories[path]
    },
  },
})
