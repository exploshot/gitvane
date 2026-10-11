import { defineComponent, h } from 'vue'
import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it, vi } from 'vitest'

import { useRepositoryViewBase } from '@/composables/useRepositoryViewBase'

const SHA = 'a'.repeat(40)

describe('useRepositoryViewBase', () => {
  it('reveals an unloaded commit in the graph', () => {
    let state!: ReturnType<typeof useRepositoryViewBase>
    const wrapper = mount(defineComponent({
      setup() {
        state = useRepositoryViewBase({
          clearNotice: vi.fn(),
          interact: vi.fn(),
          restoreScroll: vi.fn().mockResolvedValue(undefined),
        })
        return () => h('div')
      },
    }), { global: { plugins: [createPinia()] } })
    state.selectRef(SHA)
    expect(state.graphReveal.value).toEqual({ kind: 'commit', sha: SHA })
    wrapper.unmount()
  })
})
