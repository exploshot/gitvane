import { getCurrentWindow } from '@tauri-apps/api/window'
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { WINDOW_CHROME_COPY, WINDOW_CHROME_REASON_MAX_LENGTH } from '@/constants/windowChrome'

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
  const platform = import.meta.env.TAURI_ENV_PLATFORM
  if (platform) return platform === 'linux'
  if (typeof navigator === 'undefined') return false
  return /linux/i.test(navigator.userAgentData?.platform ?? navigator.platform)
}

export function useWindowChrome() {
  const enabled = usesLinuxWindowChrome()
  const maximized = ref(false)
  const error = ref<string | null>(null)
  let disposed = false
  let unlisten: (() => void) | null = null
  let refreshSequence = 0
  async function refresh(): Promise<void> {
    const sequence = ++refreshSequence
    const value = await getCurrentWindow().isMaximized()
    if (!disposed && sequence === refreshSequence) maximized.value = value
  }
  async function run(action: () => Promise<void>): Promise<void> {
    if (!enabled || disposed) return
    error.value = null
    try { await action() } catch (cause) {
      if (!disposed) error.value = describeWindowChromeFailure(cause)
    }
  }
  function minimize(): Promise<void> { return run(() => getCurrentWindow().minimize()) }
  function close(): Promise<void> { return run(() => getCurrentWindow().close()) }
  function toggleMaximize(): Promise<void> {
    return run(async () => { await getCurrentWindow().toggleMaximize(); await refresh() })
  }
  onMounted(() => {
    if (!enabled) return
    void run(async () => {
      const stop = await getCurrentWindow().onResized(() => { void run(refresh) })
      if (disposed) { stop(); return }
      unlisten = stop
      await refresh()
    })
  })
  onBeforeUnmount(() => {
    disposed = true
    unlisten?.()
  })
  return { enabled, maximized, error, minimize, close, toggleMaximize }
}
