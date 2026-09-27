import { mount } from '@vue/test-utils'
import { expect, it } from 'vitest'
import GcBrandMark from '@/components/atoms/GcBrandMark.vue'
import { BRAND_MARK_LABEL, TEAL, VIOLET } from '@/constants/brand'

it('renders the GitVane mark with the teal and violet palette colors', () => {
  const wrapper = mount(GcBrandMark)
  const svg = wrapper.get('svg')
  expect(BRAND_MARK_LABEL).toBe('GitVane')
  expect(svg.attributes('aria-label')).toBe(BRAND_MARK_LABEL)
  expect(svg.attributes('viewBox')).toBe('0 0 256 256')
  const fills = wrapper.findAll('path').map(path => path.attributes('fill'))
  expect(fills).toContain(TEAL)
  expect(fills).toContain(VIOLET)
})
