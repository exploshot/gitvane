import { onBeforeUnmount, onMounted, watch } from 'vue'

import { isIpcErrorCode } from '@/composables/useWorktrees'
import { REPOSITORY_REFRESH, REFRESH_COPY } from '@/constants/repositoryRefresh'
import { useRepositoryStore } from '@/stores/repository'
import { commands } from '@/types/generated/bindings'
import type { IpcError } from '@/types/generated/bindings'

function refreshError(reason: unknown): IpcError {
  if (typeof reason === 'object' && reason !== null && 'code' in reason && 'message' in reason
    && typeof reason.code === 'string' && isIpcErrorCode(reason.code) && typeof reason.message === 'string') {
    return { code: reason.code, message: reason.message }
  }
  return { code: 'ipc', message: reason instanceof Error ? reason.message : REFRESH_COPY.failed }
}

export function useRepositoryAutoRefresh() {
  const store = useRepositoryStore()
  let mounted = false
  let generation = 0
  let running: number | null = null
  let token: string | null = null
  let timer: ReturnType<typeof setTimeout> | undefined
  function clearTimer(): void { if (timer !== undefined) { clearTimeout(timer); timer = undefined } }
  function visible(): boolean { return document.visibilityState !== 'hidden' }
  function schedule(): void {
    clearTimer()
    if (mounted && visible() && store.repoPath !== null && store.loadState === 'ready') {
      timer = setTimeout(() => { void poll() }, REPOSITORY_REFRESH.intervalMs)
    }
  }
  async function poll(): Promise<void> {
    const current = generation
    const path = store.repoPath
    if (!mounted || !visible() || path === null || store.loadState !== 'ready' || running === current) return
    running = current
    clearTimer()
    try {
      const result = await commands.getRepositoryChangeToken(path)
      if (!mounted || !visible() || current !== generation || path !== store.repoPath) return
      if (result.status === 'error') throw result.error
      if (typeof result.data !== 'string' || !REPOSITORY_REFRESH.tokenPattern.test(result.data)) {
        throw { code: 'validation', message: REFRESH_COPY.invalid }
      }
      if (result.data !== token || store.refreshState === 'error') {
        const refreshed = await store.refreshRepository()
        if (refreshed && mounted && current === generation && path === store.repoPath) token = result.data
      }
    } catch (reason: unknown) {
      if (mounted && current === generation && path === store.repoPath) {
        store.refreshError = refreshError(reason)
        store.refreshState = 'error'
      }
    } finally {
      if (running === current) running = null
      if (current === generation) schedule()
    }
  }
  function restart(): void {
    generation += 1
    token = null
    clearTimer()
    void poll()
  }
  function wake(): void {
    if (visible()) void poll()
    else clearTimer()
  }
  watch(() => [store.repoPath, store.loadGeneration, store.loadState], restart)
  onMounted(() => {
    mounted = true
    window.addEventListener('focus', wake)
    document.addEventListener('visibilitychange', wake)
    restart()
  })
  onBeforeUnmount(() => {
    mounted = false
    store.cancelRepositoryRefresh()
    generation += 1
    clearTimer()
    window.removeEventListener('focus', wake)
    document.removeEventListener('visibilitychange', wake)
  })
  return { refresh: poll }
}
