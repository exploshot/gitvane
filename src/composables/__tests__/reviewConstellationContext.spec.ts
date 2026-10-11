import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { defineComponent, h, provide } from 'vue'

import { reviewConstellationKey, useReviewConstellationContext } from '@/composables/reviewConstellationContext'
import type { useReviewConstellationController } from '@/composables/useReviewConstellationController'

enableAutoUnmount(afterEach)

describe('useReviewConstellationContext', () => {
  it('returns the state supplied by the owning organism', () => {
    const state = { announcement: 'ready' } as unknown as ReturnType<typeof useReviewConstellationController>
    let received: ReturnType<typeof useReviewConstellationController> | null = null
    const Child = defineComponent({
      setup() {
        received = useReviewConstellationContext()
        return () => h('span')
      },
    })
    const Parent = defineComponent({
      setup() {
        provide(reviewConstellationKey, state)
        return () => h(Child)
      },
    })
    mount(Parent)
    expect(received).toBe(state)
  })
})
