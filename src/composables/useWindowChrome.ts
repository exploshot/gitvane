import { getCurrentWindow } from '@tauri-apps/api/window'
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { WINDOW_CHROME_COPY, WINDOW_CHROME_REASON_MAX_LENGTH } from '@/constants/windowChrome'
import { isLinuxPlatform } from '@/composables/usePlatform'

function stringifyRejectionReason(cause: unknown): string {
  if (typeof cause === 'string') return cause
  if (cause instanceof Error) return cause.message
  if (cause === null || cause === undefined) return ''
  if (typeof cause === 'object') {
    if ('message' in cause && typeof cause.message === 'string') return cause.message
    try { return JSON.stringify(cause) } catch { return String(cause) }
  }
  return String(cause)
}

export function describeWindowChromeFailure(cause: unknown): string {
  const reason = stringifyRejectionReason(cause).trim()
  if (reason.length === 0) return WINDOW_CHROME_COPY.failed
  return reason.length > WINDOW_CHROME_REASON_MAX_LENGTH
    ? `${reason.slice(0, WINDOW_CHROME_REASON_MAX_LENGTH)}…`
    : reason
}

export function usesLinuxWindowChrome(): boolean {
  return isLinuxPlatform()
}

export type WindowControlOperation = 'minimize' | 'close' | 'maximize' | 'refresh' | 'register'

export function useWindowChrome() {
  const enabled = usesLinuxWindowChrome()
  const maximized = ref(false)
  const outcome = ref<{ operation: WindowControlOperation; success: true } | { operation: WindowControlOperation; success: false; message: string; retry: () => Promise<void> } | null>(null)
  let disposed = false
  let unlisten: (() => void) | null = null
  let refreshSequence = 0
  async function refresh(): Promise<void> {
    const sequence = ++refreshSequence
    const value = await getCurrentWindow().isMaximized()
    if (!disposed && sequence === refreshSequence) maximized.value = value
  }
  async function run(operation: WindowControlOperation, action: () => Promise<void>): Promise<void> {
    if (!enabled || disposed) return
    try {
      await action()
      if (!disposed) outcome.value = { operation, success: true }
    } catch (cause) {
      if (!disposed) outcome.value = { operation, success: false, message: describeWindowChromeFailure(cause),
        retry: () => run(operation, action) }
    }
  }
  function minimize(): Promise<void> { return run('minimize', () => getCurrentWindow().minimize()) }
  function close(): Promise<void> { return run('close', () => getCurrentWindow().close()) }
  function toggleMaximize(): Promise<void> {
    return run('maximize', async () => { await getCurrentWindow().toggleMaximize(); await refresh() })
  }
  onMounted(() => {
    if (!enabled) return
    void run('register', async () => {
      const stop = await getCurrentWindow().onResized(() => { void run('refresh', refresh) })
      if (disposed) { stop(); return }
      unlisten?.()
      unlisten = stop
      await refresh()
    })
  })
  onBeforeUnmount(() => {
    disposed = true
    unlisten?.()
  })
  return { enabled, maximized, outcome, minimize, close, toggleMaximize }
}
