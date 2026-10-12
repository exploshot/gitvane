import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { ref } from 'vue'
import { DEFAULT_INTERFACE_SCALE_PERCENT, INTERFACE_SCALE_EVENT } from '@/constants/settings'

let zoomChain: Promise<void> = Promise.resolve()
const activeScalePercent = ref(DEFAULT_INTERFACE_SCALE_PERCENT)
let nativeScalePercent = DEFAULT_INTERFACE_SCALE_PERCENT

export function interfaceScalePercent(): number {
  return activeScalePercent.value
}

export function canvasPixelRatio(): number {
  return (window.devicePixelRatio || 1) * interfaceScalePercent() / DEFAULT_INTERFACE_SCALE_PERCENT
}

export function interfaceCoordinateScale(): number {
  if (typeof document === 'undefined' || document.documentElement.style.zoom === '') return 1
  return Number.parseFloat(document.documentElement.style.zoom) / DEFAULT_INTERFACE_SCALE_PERCENT
}

export function applyInterfaceScale(percent: number): void {
  if (typeof document === 'undefined') return
  const root = document.documentElement
  root.dataset.gcInterfaceScale = String(percent)
  activeScalePercent.value = percent
  window.dispatchEvent(new Event(INTERFACE_SCALE_EVENT))
  if (!isTauri()) {
    root.style.zoom = `${percent}%`
    return
  }
  zoomChain = zoomChain.then(async () => {
    root.style.zoom = `${percent / nativeScalePercent * DEFAULT_INTERFACE_SCALE_PERCENT}%`
    try {
      await getCurrentWebview().setZoom(percent / DEFAULT_INTERFACE_SCALE_PERCENT)
      nativeScalePercent = percent
      root.style.zoom = ''
    } catch {
      try {
        await getCurrentWebview().setZoom(DEFAULT_INTERFACE_SCALE_PERCENT / DEFAULT_INTERFACE_SCALE_PERCENT)
        nativeScalePercent = DEFAULT_INTERFACE_SCALE_PERCENT
        root.style.zoom = `${percent}%`
      } catch {
        root.style.zoom = `${percent / nativeScalePercent * DEFAULT_INTERFACE_SCALE_PERCENT}%`
      }
    }
  })
}
