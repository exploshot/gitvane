import { computed, defineComponent, h, nextTick, ref } from 'vue'
import type { ComputedRef, Ref } from 'vue'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { useScrollbarWidth } from '@/composables/useScrollbarWidth'

const POPULATION = 500
const ROW_HEIGHT = 20
const OVERSCAN = 2
const KINDS = ['scrollbar', 'fixed-rows'] as const

enableAutoUnmount(afterEach)
afterEach(() => vi.unstubAllGlobals())

function installObservers() {
  const instances: Observer[] = []
  const frames = new Map<number, FrameRequestCallback>()
  let sequence = 0
  class Observer {
    readonly disconnect = vi.fn()
    observe = vi.fn()
    constructor(readonly callback: ResizeObserverCallback) { instances.push(this) }
  }
  vi.stubGlobal('ResizeObserver', Observer)
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
    const id = ++sequence
    frames.set(id, callback)
    return id
  })
  const cancel = vi.fn((id: number) => { frames.delete(id) })
  vi.stubGlobal('cancelAnimationFrame', cancel)
  return {
    instances, frames, cancel,
    deliver(index: number, element: HTMLElement, height: number): void {
      const observer = instances[index]
      expect(observer).toBeDefined()
      const contentRect = new DOMRect(0, 0, element.clientWidth, height)
      const size = { inlineSize: contentRect.width, blockSize: height }
      const entry: ResizeObserverEntry = { target: element, contentRect, borderBoxSize: [size], contentBoxSize: [size], devicePixelContentBoxSize: [size] }
      observer!.callback([entry], observer as unknown as ResizeObserver)
    },
    async flush(): Promise<void> {
      const callbacks = [...frames.values()]
      frames.clear()
      for (const callback of callbacks) callback(performance.now())
      await nextTick()
    },
  }
}

function dimensions(element: HTMLElement, scrollbar: number, height: number): void {
  Object.defineProperties(element, {
    offsetWidth: { configurable: true, value: 100 + scrollbar },
    clientWidth: { configurable: true, value: 100 },
    clientHeight: { configurable: true, value: height },
  })
}

function mountHarness(kind: typeof KINDS[number]) {
  const readings: { target: Ref<HTMLElement | null>; value: Ref<number> | ComputedRef<number> } = { target: ref(null), value: ref(0) }
  const resize = vi.fn()
  const items = Array.from({ length: POPULATION }, (_, index) => index)
  const wrapper = mount(defineComponent({
    setup() {
      if (kind === 'scrollbar') readings.value = useScrollbarWidth(readings.target, resize)
      else {
        const virtualizer = useFixedRowVirtualizer(computed(() => items), ROW_HEIGHT, OVERSCAN)
        readings.target = virtualizer.containerRef
        readings.value = computed(() => virtualizer.visibleItems.value.length)
      }
      return () => h('output', readings.value.value)
    },
  }))
  return { wrapper, target: readings.target, resize, population: items.length, read: () => readings.value.value }
}

describe.each(KINDS)('%s resize delivery', kind => {
  it('keeps initial measurement immediate and coalesces the latest delivery outside the observer', async () => {
    const observers = installObservers()
    const harness = mountHarness(kind)
    expect(harness.population).toBe(POPULATION)
    const element = document.createElement('div')
    dimensions(element, 20, 40)
    harness.target.value = element
    await nextTick()
    expect(harness.read()).toBe(kind === 'scrollbar' ? 20 : 7)
    dimensions(element, 40, 100)
    observers.deliver(0, element, 100)
    dimensions(element, 30, 80)
    observers.deliver(0, element, 80)
    expect(observers.frames.size).toBe(1)
    expect(harness.read()).toBe(kind === 'scrollbar' ? 20 : 7)
    await observers.flush()
    expect(harness.read()).toBe(kind === 'scrollbar' ? 30 : 9)
    if (kind === 'scrollbar') expect(harness.resize).toHaveBeenCalledTimes(2)
    dimensions(element, 10, 120)
    observers.deliver(0, element, 120)
    await observers.flush()
    expect(harness.read()).toBe(kind === 'scrollbar' ? 10 : 11)
  })

  it('cancels pending measurements and rejects old callbacks after replacement and unmount', async () => {
    const observers = installObservers()
    const harness = mountHarness(kind)
    expect(harness.population).toBeGreaterThan(0)
    const first = document.createElement('div')
    const second = document.createElement('div')
    dimensions(first, 20, 40)
    dimensions(second, 30, 80)
    harness.target.value = first
    await nextTick()
    observers.deliver(0, first, 100)
    expect(observers.frames.size).toBe(1)
    harness.target.value = second
    await nextTick()
    expect(observers.frames.size).toBe(0)
    expect(observers.cancel).toHaveBeenCalledTimes(1)
    expect(harness.read()).toBe(kind === 'scrollbar' ? 30 : 9)
    harness.target.value = first
    await nextTick()
    expect(observers.instances).toHaveLength(3)
    observers.deliver(0, first, 200)
    expect(observers.frames.size).toBe(0)
    observers.deliver(2, first, 160)
    expect(observers.frames.size).toBe(1)
    harness.wrapper.unmount()
    expect(observers.frames.size).toBe(0)
    observers.deliver(2, first, 200)
    await observers.flush()
    expect(observers.frames.size).toBe(0)
    expect(harness.read()).toBe(kind === 'scrollbar' ? 20 : 7)
    for (const observer of observers.instances) expect(observer.disconnect).toHaveBeenCalledTimes(1)
  })
})
