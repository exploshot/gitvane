import { mount } from '@vue/test-utils'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { nextTick } from 'vue'
import { describe, expect, it, vi } from 'vitest'
import GcResizeHandle from '@/components/atoms/GcResizeHandle.vue'
import { RESIZE_HANDLE_GUTTER_TOKEN, RESIZE_HANDLE_MIN_HIT_AREA_PX } from '@/constants/repositoryWorkbench'

async function pointer(element: Element, type: string, pointerId: number, coordinate: number): Promise<void> {
  const event = new MouseEvent(type, { button: 0, clientX: coordinate, clientY: coordinate, bubbles: true })
  Object.defineProperty(event, 'pointerId', { value: pointerId })
  element.dispatchEvent(event)
  await nextTick()
}

describe('pane resizing', () => {
  it('bounds keyboard resizing and exposes the current accessible value', async () => {
    const wrapper = mount(GcResizeHandle, { props: { modelValue: 220, min: 160, max: 420, label: 'Explorer' } })
    await wrapper.trigger('keydown', { key: 'ArrowRight' })
    await wrapper.trigger('keydown', { key: 'Home' })
    await wrapper.trigger('keydown', { key: 'End' })
    expect(wrapper.emitted('update:modelValue')).toEqual([[232], [160], [420]])
    expect(wrapper.attributes('aria-valuenow')).toBe('220')
    wrapper.unmount()
  })
  it.each([
    { axis: 'x' as const, direction: 1 as const, expected: [222, 420, 160] },
    { axis: 'x' as const, direction: -1 as const, expected: [219, 160, 420] },
    { axis: 'y' as const, direction: -1 as const, expected: [219, 160, 420] },
  ])('emits bounded integer sizes for fractional $axis pointer positions with direction $direction', async ({ axis, direction, expected }) => {
    const wrapper = mount(GcResizeHandle, { props: { modelValue: 220.4, min: 160, max: 420, label: 'Pane', axis, direction } })
    const capture = vi.fn()
    Object.defineProperty(wrapper.element, 'setPointerCapture', { value: capture })
    await pointer(wrapper.element, 'pointerdown', 7, 10.25)
    expect(capture).toHaveBeenCalledWith(7)
    await pointer(wrapper.element, 'pointermove', 8, 99.5)
    expect(wrapper.emitted('update:modelValue')).toBeUndefined()
    for (const coordinate of [11.5, 10000.75, -10000.75]) {
      await pointer(wrapper.element, 'pointermove', 7, coordinate)
    }
    expect(wrapper.emitted('update:modelValue')).toEqual(expected.map(value => [value]))
    await pointer(wrapper.element, 'pointerup', 7, 11.5)
    await pointer(wrapper.element, 'pointermove', 7, 40.5)
    expect(wrapper.emitted('update:modelValue')).toHaveLength(3)
    wrapper.unmount()
  })
  it('inverts the bottom pane direction', async () => {
    const wrapper = mount(GcResizeHandle, { props: { modelValue: 300, min: 140, max: 640, label: 'Diff', axis: 'y', direction: -1 } })
    await wrapper.trigger('keydown', { key: 'ArrowUp' })
    expect(wrapper.emitted('update:modelValue')).toEqual([[312]])
    wrapper.unmount()
  })
  it.each([
    { axis: 'x' as const, dimension: 'width' },
    { axis: 'y' as const, dimension: 'height' },
  ])('sizes the $axis-axis element itself to the full gutter token, matching the previous 11px hit area', ({ axis, dimension }) => {
    const wrapper = mount(GcResizeHandle, { props: { modelValue: 220, min: 160, max: 420, label: 'Pane', axis } })
    expect(wrapper.element.style.getPropertyValue(dimension)).toBe(`var(${RESIZE_HANDLE_GUTTER_TOKEN})`)
    wrapper.unmount()
  })
  it('resolves the gutter token to a hit area no smaller than the pre-gutter 5px bar + 2x3px hit padding', () => {
    const tokensPath = fileURLToPath(new URL('../../../styles/tokens.css', import.meta.url))
    const tokens = readFileSync(tokensPath, 'utf-8')
    const declaration = tokens.match(new RegExp(`${RESIZE_HANDLE_GUTTER_TOKEN}:\\s*([\\d.]+)px`))
    expect(declaration).not.toBeNull()
    const gutterPx = Number(declaration?.[1])
    expect(gutterPx).toBeGreaterThanOrEqual(RESIZE_HANDLE_MIN_HIT_AREA_PX)
  })
  it('shows a grip only via the dragging class and keeps the rest of the gutter transparent for the panel gap', async () => {
    const wrapper = mount(GcResizeHandle, { props: { modelValue: 220, min: 160, max: 420, label: 'Pane' } })
    expect(wrapper.classes()).not.toContain('dragging')
    expect(wrapper.element.style.getPropertyValue('background')).toBe('')
    Object.defineProperty(wrapper.element, 'setPointerCapture', { value: vi.fn() })
    await pointer(wrapper.element, 'pointerdown', 3, 10)
    expect(wrapper.classes()).toContain('dragging')
    await pointer(wrapper.element, 'pointerup', 3, 10)
    expect(wrapper.classes()).not.toContain('dragging')
    wrapper.unmount()
  })
})
