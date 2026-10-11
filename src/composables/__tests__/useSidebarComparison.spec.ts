import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { describe, expect, it } from 'vitest'
import { defineComponent } from 'vue'
import { useSidebarComparison } from '@/composables/useSidebarComparison'
import { useRepositoryStore } from '@/stores/repository'

describe('useSidebarComparison', () => {
  it('clears comparison state on close', () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    let comparison!: ReturnType<typeof useSidebarComparison>
    const wrapper = mount(defineComponent({ setup() {
      comparison = useSidebarComparison(useRepositoryStore())
      return () => null
    } }), { global: { plugins: [pinia] } })
    comparison.comparisonPath.value = '/repo'
    comparison.comparisonTarget.value = 'main'
    comparison.comparisonLoaded.value = true
    comparison.closeComparison()
    expect(comparison.comparisonPath.value).toBeNull()
    expect(comparison.comparisonLoaded.value).toBe(false)
    wrapper.unmount()
  })
})
