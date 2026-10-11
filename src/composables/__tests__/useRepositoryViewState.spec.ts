import { defineComponent, h } from 'vue'
import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it } from 'vitest'

import { useRepositoryViewBase } from '@/composables/useRepositoryViewBase'
import { useRepositoryViewState } from '@/composables/useRepositoryViewState'

describe('useRepositoryViewState', () => {
  it('captures graph scroll positions for view restoration', () => {
    let state!: {
      base: ReturnType<typeof useRepositoryViewBase>
      persistence: ReturnType<typeof useRepositoryViewState>
    }
    const wrapper = mount(defineComponent({
      setup() {
        let controls!: Parameters<typeof useRepositoryViewBase>[0]
        const base = useRepositoryViewBase({
          clearNotice: () => controls.clearNotice(),
          interact: event => controls.interact(event),
          restoreScroll: (snapshot, current) => controls.restoreScroll(snapshot, current),
        })
        const persistence = useRepositoryViewState(base, value => { controls = value })
        state = { base, persistence }
        return () => h('div')
      },
    }), { global: { plugins: [createPinia()] } })
    const graph = document.createElement('div')
    graph.dataset.ui = 'history-scroll'
    graph.scrollTop = 123
    state.persistence.captureScroll({ target: graph } as unknown as Event)
    expect(state.base.graphScrollTop.value).toBe(123)
    wrapper.unmount()
  })
})
