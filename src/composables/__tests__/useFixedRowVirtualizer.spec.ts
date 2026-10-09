import { computed, defineComponent, h, nextTick, ref } from 'vue'
import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'

const ROW_HEIGHT_PX = 20
const TALL_ROW_HEIGHT_PX = 40
const OVERSCAN_ROWS = 2
const SCROLLED_TOP_PX = 200

function mountHarness(populationSize: number, clampScroll = true, rowHeightPx = ref(ROW_HEIGHT_PX)) {
  const items = ref(Array.from({ length: populationSize }, (_unused, index) => index))
  const component = defineComponent({
    setup() {
      const source = computed(() => items.value)
      const { containerRef, visibleItems, range, totalHeightPx, onScroll } = useFixedRowVirtualizer(source, rowHeightPx, OVERSCAN_ROWS, { clampScroll })
      return () => h('div', { ref: containerRef, onScroll }, [
        h('div', { style: { height: `${totalHeightPx.value}px` } },
          visibleItems.value.map(item => h('div', { key: item, 'data-row': item }))),
        h('div', { 'data-first': range.value.first, 'data-last': range.value.last }),
      ])
    },
  })
  return { wrapper: mount(component), items, rowHeightPx }
}

describe('useFixedRowVirtualizer', () => {
  it('recomputes the scrolled row window and total height when row height changes', async () => {
    const POPULATION = 100
    const { wrapper, items, rowHeightPx } = mountHarness(POPULATION)
    const container = wrapper.element as HTMLElement
    expect(items.value.length).toBeGreaterThan(0)
    Object.defineProperty(container, 'scrollTop', { value: SCROLLED_TOP_PX, writable: true })
    await wrapper.trigger('scroll')

    const initialFirst = Math.floor(SCROLLED_TOP_PX / ROW_HEIGHT_PX) - OVERSCAN_ROWS
    expect(Number(wrapper.get('[data-first]').attributes('data-first'))).toBe(initialFirst)
    expect(wrapper.get('[data-row]').attributes('data-row')).toBe(String(items.value[initialFirst]))
    expect((wrapper.get('[data-first]').element.previousElementSibling as HTMLElement).style.height).toBe(`${items.value.length * ROW_HEIGHT_PX}px`)

    rowHeightPx.value = TALL_ROW_HEIGHT_PX
    await nextTick()

    const tallFirst = Math.floor(SCROLLED_TOP_PX / TALL_ROW_HEIGHT_PX) - OVERSCAN_ROWS
    const visibleRows = wrapper.findAll('[data-row]')
    expect(visibleRows.length).toBeGreaterThan(0)
    expect(Number(wrapper.get('[data-first]').attributes('data-first'))).toBe(tallFirst)
    expect(visibleRows[0]?.attributes('data-row')).toBe(String(items.value[tallFirst]))
    expect((wrapper.get('[data-first]').element.previousElementSibling as HTMLElement).style.height).toBe(`${items.value.length * TALL_ROW_HEIGHT_PX}px`)
    wrapper.unmount()
  })

  it('recomputes the visible range from a replacement container scroll offset', async () => {
    const POPULATION = 100
    const items = ref(Array.from({ length: POPULATION }, (_unused, index) => index))
    const replaced = ref(false)
    const component = defineComponent({
      setup() {
        const { containerRef, range, onScroll } = useFixedRowVirtualizer(computed(() => items.value), ROW_HEIGHT_PX, OVERSCAN_ROWS)
        return () => h('section', [
          h('button', { type: 'button', onClick: () => { replaced.value = !replaced.value } }),
          h('div', { key: String(replaced.value), ref: containerRef, onScroll, 'data-scroll': true }),
          h('span', { 'data-first': range.value.first }),
          h('span', { 'data-last': range.value.last }),
        ])
      },
    })
    const wrapper = mount(component)
    const originalContainer = wrapper.get('[data-scroll]')
    Object.defineProperty(originalContainer.element, 'scrollTop', { value: 800, writable: true })
    await originalContainer.trigger('scroll')
    expect(Number(wrapper.get('[data-first]').attributes('data-first'))).toBeGreaterThan(0)

    await wrapper.get('button').trigger('click')
    await nextTick()

    expect(Number(wrapper.get('[data-first]').attributes('data-first'))).toBe(0)
    expect(Number(wrapper.get('[data-last]').attributes('data-last'))).toBeGreaterThan(0)
    wrapper.unmount()
  })

  it('keeps filtered matches mounted after scrolling deep into a large population', async () => {
    const { wrapper, items } = mountHarness(10_000)
    const container = wrapper.element as HTMLElement
    container.scrollTop = 160_000
    await wrapper.trigger('scroll')
    expect(Number(wrapper.get('[data-row]').attributes('data-row'))).toBeGreaterThan(100)
    items.value = [7, 9]
    await nextTick()
    expect(wrapper.findAll('[data-row]').map(row => row.attributes('data-row'))).toEqual(['7', '9'])
    expect(container.scrollTop).toBeLessThanOrEqual(items.value.length * ROW_HEIGHT_PX)
    wrapper.unmount()
  })

  it('leaves the container offset to the browser when the owner has content after the rows', async () => {
    const { wrapper, items } = mountHarness(1_000, false)
    const container = wrapper.element as HTMLElement
    const offset = 900 * ROW_HEIGHT_PX
    Object.defineProperty(container, 'scrollTop', { value: 0, writable: true })
    container.scrollTop = offset
    await wrapper.trigger('scroll')
    items.value = items.value.slice(0, 10)
    await nextTick()
    expect(items.value.length * ROW_HEIGHT_PX).toBeLessThan(offset)
    expect(container.scrollTop).toBe(offset)
    wrapper.unmount()
  })

  it('mounts a bounded row window regardless of population size, with a runtime-derived floor', () => {
    const POPULATION = 10_000
    const { wrapper } = mountHarness(POPULATION)
    const mountedRows = wrapper.findAll('[data-row]')
    const boundedWindow = 1 + OVERSCAN_ROWS * 2
    expect(mountedRows.length).toBeGreaterThan(0)
    expect(mountedRows.length).toBeLessThanOrEqual(boundedWindow)
    expect(mountedRows.length).toBeLessThan(POPULATION)
  })

  it('advances the window on scroll without mounting the whole population', async () => {
    const POPULATION = 500
    const { wrapper } = mountHarness(POPULATION)
    const container = wrapper.element as HTMLElement
    Object.defineProperty(container, 'scrollTop', { value: 0, writable: true })
    container.scrollTop = 200
    await wrapper.trigger('scroll')
    await nextTick()
    const firstRow = wrapper.get('[data-row]').attributes('data-row')
    expect(Number(firstRow)).toBeGreaterThan(0)
  })
})
