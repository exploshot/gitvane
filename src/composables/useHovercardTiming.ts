import { onScopeDispose, ref } from 'vue'

const openHovercards = new Set<() => void>()

export function useHovercardTiming(delayMs: number, closeDelayMs: number, pinAfterMs: number, close: () => void) {
  const pinned = ref(false)
  let openTimer: ReturnType<typeof setTimeout> | null = null
  let closeTimer: ReturnType<typeof setTimeout> | null = null
  let pinTimer: ReturnType<typeof setTimeout> | null = null

  function cancelOpen(): void {
    if (openTimer !== null) clearTimeout(openTimer)
    openTimer = null
  }
  function cancelClose(): void {
    if (closeTimer !== null) clearTimeout(closeTimer)
    closeTimer = null
  }
  function cancelPin(): void {
    if (pinTimer !== null) clearTimeout(pinTimer)
    pinTimer = null
  }
  function reset(): void {
    openHovercards.delete(close)
    cancelOpen()
    cancelClose()
    cancelPin()
    pinned.value = false
  }
  function scheduleOpen(open: () => void): void {
    cancelOpen()
    openTimer = setTimeout(() => { openTimer = null; open() }, delayMs)
  }
  function opened(anchor: HTMLElement, pointer: boolean): void {
    if (anchor.closest('[data-commit-hovercard], [data-issue-hovercard]') === null) {
      for (const dismiss of [...openHovercards]) dismiss()
    }
    openHovercards.add(close)
    cancelPin()
    pinned.value = false
    if (pointer) resumePin()
  }
  function resumePin(): void {
    if (pinned.value || pinTimer !== null) return
    pinTimer = setTimeout(() => { pinTimer = null; pinned.value = true; cancelClose() }, pinAfterMs)
  }
  function leaveTrigger(): void {
    cancelOpen()
    scheduleClose()
  }
  function scheduleClose(): void {
    if (pinned.value) return
    cancelClose()
    closeTimer = setTimeout(() => { closeTimer = null; close() }, closeDelayMs)
  }
  onScopeDispose(reset)
  return { pinned, cancelOpen, cancelClose, cancelPin, reset, scheduleOpen, opened, resumePin, leaveTrigger, scheduleClose }
}
