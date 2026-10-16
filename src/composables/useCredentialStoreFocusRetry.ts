import { onBeforeUnmount, onMounted } from 'vue'

import { retryCredentialStore } from '@/api/credentialStore'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { useMessagesStore } from '@/stores/messages'
import { useProvidersStore } from '@/stores/providers'
import { errorMessage } from '@/utils/ipcError'

type WaitingSurface = { waiting: () => boolean; reload: () => void | Promise<void> }

const surfaces = new Set<WaitingSurface>()
let timer: ReturnType<typeof setTimeout> | null = null
let inFlight: Promise<void> | null = null

function clearTimer(): void {
  if (timer !== null) clearTimeout(timer)
  timer = null
}

async function retryWaitingSurfaces(): Promise<void> {
  timer = null
  if (inFlight !== null || document.visibilityState === 'hidden') return
  const waiting = [...surfaces].filter(surface => surface.waiting())
  if (waiting.length === 0) return
  const request = retryCredentialStore(async () => {
    await useProvidersStore().loadAccounts()
    await Promise.all(waiting.filter(surface => surfaces.has(surface)).map(surface => surface.reload()))
    useMessagesStore().dismissKey('credential-store:focus-retry')
  }).catch((reason: unknown) => {
    useMessagesStore().add({ key: 'credential-store:focus-retry',
      failure: { kind: 'provider-account', code: CREDENTIAL_STORE_UNAVAILABLE_CODE },
      severity: 'error', source: CREDENTIAL_STORE_COPY.retryAccounts,
      text: errorMessage(reason, CREDENTIAL_STORE_COPY.unavailable) })
  })
  inFlight = request
  await request
  if (inFlight === request) inFlight = null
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
