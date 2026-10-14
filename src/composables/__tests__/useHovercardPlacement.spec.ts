import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'
import { ISSUE_HOVER } from '@/constants/issueHover'
import { useHovercardPlacement } from '@/composables/useHovercardPlacement'

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); document.body.innerHTML = '' })

it('bounds placement, repositions on resize, dismisses disconnected anchors and cleans up', async () => {
  vi.stubGlobal('innerWidth', 420)
  vi.stubGlobal('innerHeight', 320)
  let anchorLeft = 40
  const rect = (left: number, top: number, width: number, height: number) => ({ left, top, right: left + width, bottom: top + height, width, height, x: left, y: top, toJSON() {} })
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    return this.hasAttribute('data-panel') ? rect(0, 0, 180, 100) : rect(anchorLeft, 80, 20, 20)
  })
  const observerDisconnect = vi.fn()
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() { observerDisconnect() } })
  const anchor = document.createElement('button')
  document.body.append(anchor)
  const dismiss = vi.fn()
  const Harness = defineComponent({
    setup() {
      const placement = useHovercardPlacement(() => anchor, dismiss)
      return () => h('div', { 'data-panel': '', ref: placement.panel, style: {
        left: `${placement.left.value}px`, top: `${placement.top.value}px`,
        width: `${placement.width.value}px`, maxHeight: `${placement.maximumHeight.value}px`,
        visibility: placement.ready.value ? 'visible' : 'hidden',
      } })
    },
  })
  const wrapper = mount(Harness, { attachTo: document.body })
  await flushPromises()
  const panel = wrapper.element as HTMLElement
  expect(panel.style.visibility).toBe('visible')
  expect(Number.parseFloat(panel.style.left)).toBe(40)
  expect(Number.parseFloat(panel.style.maxHeight)).toBe(320 - ISSUE_HOVER.margin * 2)
  anchorLeft = 100
  window.dispatchEvent(new Event('resize'))
  await flushPromises()
  expect(Number.parseFloat(panel.style.left)).toBe(100)
  anchor.remove()
  window.dispatchEvent(new Event('resize'))
  await flushPromises()
  expect(dismiss).toHaveBeenCalledTimes(1)
  wrapper.unmount()
  expect(observerDisconnect).toHaveBeenCalledTimes(1)
})
