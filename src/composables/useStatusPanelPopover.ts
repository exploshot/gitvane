import { computed, nextTick, onBeforeUnmount, ref, type Ref } from 'vue'

import { trapTab } from '@/composables/useFocusTrap'
import { CONTEXT_MENU_GEOMETRY } from '@/constants/contextMenu'

type StatusPanelTrigger = {
  focus: () => void
  getElement: () => HTMLElement | null
}

type StatusPanelPopoverOptions = {
  onOpen?: () => void
  onClose?: () => void
}

type Viewport = {
  width: number
  height: number
}

export function statusPanelPosition(anchor: HTMLElement, panel: HTMLElement, viewport: Viewport) {
  const rect = anchor.getBoundingClientRect()
  const margin = CONTEXT_MENU_GEOMETRY.viewportMargin
  const bottom = Math.max(margin, viewport.height - rect.top + CONTEXT_MENU_GEOMETRY.triggerGap)
  const spaceAbove = viewport.height - bottom - margin
  const top = spaceAbove > 0 ? null : Math.max(margin,
    Math.min(rect.bottom + CONTEXT_MENU_GEOMETRY.triggerGap, viewport.height - margin * 2))
  return {
    bottom,
    top,
    maxHeight: top === null ? spaceAbove : viewport.height - top - margin,
    left: Math.max(margin,
      Math.min(rect.left, viewport.width - panel.offsetWidth - margin)),
  }
}

export function useStatusPanelPopover<Trigger extends StatusPanelTrigger>(
  trigger: Ref<Trigger | null>, options: StatusPanelPopoverOptions = {},
) {
  const open = ref(false)
  const panel = ref<HTMLElement | null>(null)
  const panelBottom = ref(0)
  const panelTop = ref<number | null>(null)
  const panelLeft = ref(0)
  const panelMaxHeight = ref(0)
  const style = computed(() => ({
    bottom: panelTop.value === null ? `${panelBottom.value}px` : 'auto',
    top: panelTop.value === null ? 'auto' : `${panelTop.value}px`,
    left: `${panelLeft.value}px`,
    maxWidth: `calc(100vw - ${CONTEXT_MENU_GEOMETRY.viewportMargin * 2}px)`,
    maxHeight: `${panelMaxHeight.value}px`,
    zIndex: CONTEXT_MENU_GEOMETRY.layer,
  }))

  function place(): void {
    const anchor = trigger.value?.getElement() ?? null
    const element = panel.value
    if (anchor === null || element === null) return
    const position = statusPanelPosition(anchor, element, {
      width: window.innerWidth,
      height: window.innerHeight,
    })
    panelBottom.value = position.bottom
    panelTop.value = position.top
    panelLeft.value = position.left
    panelMaxHeight.value = position.maxHeight
  }

  function setPanel(element: HTMLElement | null): void {
    panel.value = element
  }

  function removeResizeListener(): void {
    window.removeEventListener('resize', onResize)
  }

  function close(restore = false): void {
    const wasOpen = open.value
    open.value = false
    removeResizeListener()
    if (!wasOpen) return
    options.onClose?.()
    if (restore) {
      void nextTick(() => {
        if (trigger.value?.getElement()?.isConnected === true) trigger.value.focus()
      })
    }
  }

  function onResize(): void {
    close()
  }

  async function show(): Promise<void> {
    if (open.value) return
    open.value = true
    options.onOpen?.()
    window.addEventListener('resize', onResize)
    await nextTick()
    if (!open.value) return
    place()
    panel.value?.focus()
  }

  function toggle(): void {
    if (open.value) close(true)
    else void show()
  }

  function onKeydown(event: KeyboardEvent): void {
    trapTab(panel.value, event)
  }

  onBeforeUnmount(() => close())

  return { open, panel, style, close, show, toggle, onKeydown, setPanel }
}
