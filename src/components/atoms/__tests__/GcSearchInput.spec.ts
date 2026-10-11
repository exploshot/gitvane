import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'

describe('GcSearchInput', () => {
  it('labels and forwards search input attributes', async () => {
    const wrapper = mount(GcSearchInput, {
      props: { modelValue: '', label: 'Find commits', placeholder: 'Search history' },
      attrs: { 'data-ui': 'search-field', autocomplete: 'off' },
    })
    const input = wrapper.get('input')
    expect(input.attributes('type')).toBe('search')
    expect(input.attributes('aria-label')).toBe('Find commits')
    expect(input.attributes('placeholder')).toBe('Search history')
    expect(input.attributes('data-ui')).toBe('search-field')
    expect(input.attributes('autocomplete')).toBe('off')
    await input.setValue('feature')
    expect(wrapper.emitted('update:modelValue')?.[0]).toEqual(['feature'])
  })
})
