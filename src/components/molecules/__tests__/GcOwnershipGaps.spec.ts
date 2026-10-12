import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { mount } from '@vue/test-utils'
import { parse as parseCss } from 'postcss'
import { parse as parseSfc } from 'vue/compiler-sfc'
import { expect, it } from 'vitest'

import GcOwnershipGaps from '@/components/molecules/GcOwnershipGaps.vue'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'

it('renders unavailable ownership coverage as a padded inline hint', () => {
  const wrapper = mount(GcOwnershipGaps, { props: {
    result: { state: 'unavailable', reason: 'unavailable' }, showUnavailable: true,
  } })
  const hint = wrapper.get('.review-analysis-owners-unavailable')
  expect(hint.attributes('role')).toBe('status')
  expect(hint.text()).toBe(REVIEW_ANALYSIS_COPY.ownersUnavailable)

  const { descriptor } = parseSfc(readFileSync(resolve('src/components/molecules/GcOwnershipGaps.vue'), 'utf8'))
  expect(descriptor.styles.length).toBeGreaterThan(0)
  const styles = parseCss(descriptor.styles.map(style => style.content).join('\n'))
  const declarations = new Map<string, string>()
  styles.walkRules('.review-analysis-inline-hint', rule => {
    rule.walkDecls(declaration => { declarations.set(declaration.prop, declaration.value) })
  })
  expect(declarations.size).toBeGreaterThan(0)
  expect(declarations.get('margin')).toBe('0')
  expect(declarations.get('padding')).toBe('var(--gc-size-10) var(--gc-size-12)')
  expect(declarations.get('color')).toBe('var(--gc-tx3)')
  expect(declarations.get('font-size')).toBe('var(--gc-size-11)')
})
