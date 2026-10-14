import { nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { ISSUE_HOVER } from '@/constants/issueHover'
import { hovercardPosition } from '@/composables/hovercardPosition'

export function useHovercardPlacement(anchor: () => HTMLElement, dismiss: () => void) {
  const panel = ref<HTMLElement | null>(null)
  const left = ref<number>(ISSUE_HOVER.margin)
  const top = ref<number>(ISSUE_HOVER.margin)
  const width = ref<number>(ISSUE_HOVER.width)
  const maximumHeight = ref(0)
  const ready = ref(false)
  let positioning = 0
  let resize: ResizeObserver | null = null

  async function update(): Promise<void> {
    const run = ++positioning
    width.value = Math.max(0, Math.min(ISSUE_HOVER.width, window.innerWidth - ISSUE_HOVER.margin * 2))
    maximumHeight.value = Math.max(0, window.innerHeight - ISSUE_HOVER.margin * 2)
    await nextTick()
    if (run !== positioning || panel.value === null) return
    const target = anchor()
    if (!target.isConnected) { dismiss(); return }
    const coordinates = hovercardPosition(target.getBoundingClientRect(), panel.value.getBoundingClientRect(), window.innerWidth, window.innerHeight)
    left.value = coordinates.left
    top.value = coordinates.top
    ready.value = true
  }

  watch(panel, element => {
    resize?.disconnect()
    if (element !== null) {
      resize = new ResizeObserver(() => { void update() })
      resize.observe(element)
      void update()
    }
  }, { flush: 'post' })

  window.addEventListener('resize', update)
  onBeforeUnmount(() => {
    positioning += 1
    resize?.disconnect()
    window.removeEventListener('resize', update)
  })

  return { panel, left, top, width, maximumHeight, ready, update }
}
