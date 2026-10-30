import { onBeforeUnmount, onMounted } from 'vue'

import { CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS } from '@/constants/credentialStore'
import { useProvidersStore } from '@/stores/providers'

type WaitingSurface = { waiting: () => boolean; reload: () => void | Promise<void> }

const surfaces = new Set<WaitingSurface>()
let timer: ReturnType<typeof setTimeout> | null = null
let inFlight: Promise<void> | null = null
let retryRequested = false

function clearTimer(): void {
  if (timer !== null) clearTimeout(timer)
  timer = null
}

async function retryWaitingSurfaces(): Promise<void> {
  timer = null
  if (document.visibilityState === 'hidden') return
  if (inFlight !== null) { retryRequested = true; return }
  const waiting = new Set([...surfaces].filter(surface => surface.waiting()))
  if (waiting.size === 0) return
  const request = useProvidersStore().retryWaitingAccounts(() => [...surfaces]
    .filter(surface => waiting.has(surface) || surface.waiting())
    .map(surface => surface.reload))
  inFlight = request
  await request
  if (inFlight !== request) return
  inFlight = null
  if (!retryRequested) return
  retryRequested = false
  await retryWaitingSurfaces()
}

function scheduleRetry(): void {
  if (document.visibilityState === 'hidden' || ![...surfaces].some(surface => surface.waiting())) return
  clearTimer()
  timer = setTimeout(() => { void retryWaitingSurfaces() }, CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
}

function onVisibility(): void {
  if (document.visibilityState === 'hidden') clearTimer()
  else scheduleRetry()
}

export function useCredentialStoreFocusRetry(waiting: () => boolean, reload: () => void | Promise<void>): void {
  const surface = { waiting, reload }
  onMounted(() => {
    if (surfaces.size === 0) {
      window.addEventListener('focus', scheduleRetry)
      document.addEventListener('visibilitychange', onVisibility)
    }
    surfaces.add(surface)
  })
  onBeforeUnmount(() => {
    surfaces.delete(surface)
    if (surfaces.size === 0) {
      clearTimer()
      window.removeEventListener('focus', scheduleRetry)
      document.removeEventListener('visibilitychange', onVisibility)
    }
  })
}
