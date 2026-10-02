import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, nextTick, ref } from 'vue'

import { hasContentBelow, SCROLL_OVERFLOW_TOLERANCE_PX, useScrollOverflowCue } from '@/composables/useScrollOverflowCue'

type Metrics = { scrollTop: number; clientHeight: number; scrollHeight: number }

class RecordingResizeObserver {
  static instances: RecordingResizeObserver[] = []
  readonly targets = new Set<Element>()
  constructor(readonly callback: ResizeObserverCallback) { RecordingResizeObserver.instances.push(this) }
  observe(target: Element): void { this.targets.add(target) }
  unobserve(target: Element): void { this.targets.delete(target) }
  disconnect(): void { this.targets.clear() }
  fire(): void { this.callback([], this as unknown as ResizeObserver) }
}

function stubMetrics(element: HTMLElement, metrics: Metrics): void {
  for (const key of Object.keys(metrics) as (keyof Metrics)[]) {
    Object.defineProperty(element, key, { configurable: true, get: () => metrics[key] })
  }
}

afterEach(() => {
  RecordingResizeObserver.instances = []
  vi.unstubAllGlobals()
})

describe('hasContentBelow', () => {
  const cases = [
    { scrollTop: 0, clientHeight: 678, scrollHeight: 1106, expected: true },
    { scrollTop: 428, clientHeight: 678, scrollHeight: 1106, expected: false },
    { scrollTop: 428 - SCROLL_OVERFLOW_TOLERANCE_PX, clientHeight: 678, scrollHeight: 1106, expected: false },
    { scrollTop: 0, clientHeight: 678, scrollHeight: 678, expected: false },
  ] as const

  it('reports hidden content only while entries remain below the visible edge', () => {
    const results = cases.map(element => hasContentBelow(element))
    expect(new Set(results)).toEqual(new Set([true, false]))
    expect(results).toEqual(cases.map(({ expected }) => expected))
  })
})

describe('useScrollOverflowCue', () => {
  it('updates the cue from the resize observer on the scroller and its content without a manual update', async () => {
    vi.stubGlobal('ResizeObserver', RecordingResizeObserver)
    const metrics: Metrics = { scrollTop: 0, clientHeight: 100, scrollHeight: 100 }
    let cue: ReturnType<typeof useScrollOverflowCue> | undefined
    const wrapper = mount(defineComponent({
      setup() {
        const scroller = ref<HTMLElement | null>(null)
        const content = ref<HTMLElement | null>(null)
        cue = useScrollOverflowCue(scroller, content)
        return () => h('div', { ref: scroller, 'data-scroller': '' }, [h('div', { ref: content, 'data-content': '' })])
      },
    }))
    stubMetrics(wrapper.get('[data-scroller]').element as HTMLElement, metrics)
    await nextTick()
    if (cue === undefined) throw new Error('cue was not created')
    const observers = RecordingResizeObserver.instances.filter(observer => observer.targets.size > 0)
    expect(observers).toHaveLength(1)
    const observer = observers[0]!
    expect([...observer.targets]).toEqual([wrapper.get('[data-scroller]').element, wrapper.get('[data-content]').element])
    expect(cue.moreBelow.value).toBe(false)
    metrics.scrollHeight = 300
    observer.fire()
    expect(cue.moreBelow.value).toBe(true)
    metrics.scrollTop = metrics.scrollHeight - metrics.clientHeight
    observer.fire()
    expect(cue.moreBelow.value).toBe(false)
    wrapper.unmount()
    expect(observer.targets.size).toBe(0)
  })
})
