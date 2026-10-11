import { createPinia } from 'pinia'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, reactive } from 'vue'

import { useReviewConstellationController } from '@/composables/useReviewConstellationController'
import type { ReviewConstellationEmit } from '@/composables/reviewConstellationTypes'
import { constellationProps, oneFileAnalysis } from '@/composables/__tests__/reviewConstellationFixture'

enableAutoUnmount(afterEach)

describe('useReviewConstellationController', () => {
  it('routes recovery and layout actions through the existing emit contract', () => {
    const props = reactive(constellationProps())
    const emitted = vi.fn()
    let controller: ReturnType<typeof useReviewConstellationController> | null = null
    const Harness = defineComponent({
      setup() {
        controller = useReviewConstellationController(props, emitted as ReviewConstellationEmit)
        return () => h('div')
      },
    })
    mount(Harness, { global: { plugins: [createPinia()] } })
    if (controller === null) throw new Error('Missing constellation controller')
    const state: ReturnType<typeof useReviewConstellationController> = controller
    state.primaryAction()
    expect(emitted).toHaveBeenLastCalledWith('analyze')
    props.canRecover = true
    state.primaryAction()
    expect(emitted).toHaveBeenLastCalledWith('recover')
    props.recovery = 'linkLocalRepository'
    state.primaryAction()
    expect(emitted).toHaveBeenLastCalledWith('linkRepository')
    state.setLayoutMode('source')
    expect(state.layoutMode.value).toBe('source')
  })

  it('emits density changes only for an active analysis scope', () => {
    const props = reactive(constellationProps())
    const emitted = vi.fn()
    let controller: ReturnType<typeof useReviewConstellationController> | null = null
    const Harness = defineComponent({
      setup() {
        controller = useReviewConstellationController(props, emitted as ReviewConstellationEmit)
        return () => h('div')
      },
    })
    mount(Harness, { global: { plugins: [createPinia()] } })
    if (controller === null) throw new Error('Missing constellation controller')
    const state: ReturnType<typeof useReviewConstellationController> = controller
    state.chooseDensity('1x')
    expect(emitted).not.toHaveBeenCalledWith('setDensity', expect.anything())
    props.analysis = oneFileAnalysis()
    state.chooseDensity('1x')
    expect(emitted).toHaveBeenCalledWith('setDensity', { providerAccountId: 'account', density: '1x' })
  })
})
