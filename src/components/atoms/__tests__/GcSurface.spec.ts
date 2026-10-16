import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { mount } from '@vue/test-utils'
import { parse as parseCss, type Root } from 'postcss'
import { describe, expect, it } from 'vitest'
import GcSurface from '@/components/atoms/GcSurface.vue'

const TONES = ['raised', 'sunken'] as const
const PADDINGS = ['none', 'sm', 'md'] as const
const SURFACE_PATH = 'src/components/atoms/GcSurface.vue'
const MENU_ITEM_PATH = 'src/components/atoms/GcMenuItem.vue'
const TOKENS_PATH = 'src/styles/tokens.css'
const MENU_SURFACE_SELECTOR = '.gc-surface.gc-surface--menu'
const MENU_ITEM_SELECTOR = '.gc-surface--menu :deep([role="menuitem"])'
const DISABLED_MENU_ITEM_SELECTOR = '.gc-surface--menu :deep([role="menuitem"]:disabled)'
const UNAVAILABLE_MENU_ITEM_SELECTOR = '.gc-surface--menu :deep([role="menuitem"][aria-disabled="true"])'
const DISABLED_ATOM_SELECTOR = '.gc-menu-item:disabled'
const UNAVAILABLE_ATOM_SELECTOR = '.gc-menu-item[aria-disabled="true"]'
const DIMMED_TOKEN = '--gc-dimmed'

function componentStyles(path: string): Root {
  const source = readFileSync(resolve(process.cwd(), path), 'utf8')
  const sfcDocument = new DOMParser().parseFromString(source, 'text/html')
  const styles = sfcDocument.querySelectorAll('style[scoped]')
  expect(styles).toHaveLength(1)
  const style = styles[0]
  if (style === undefined || style.textContent === null) throw new Error(`Scoped style block is missing in ${path}`)
  return parseCss(style.textContent, { from: path })
}

function declarations(root: Root, selector: string): Map<string, string> {
  const values = new Map<string, string>()
  let ruleCount = 0
  root.walkRules(rule => {
    if (!rule.selectors.includes(selector)) return
    ruleCount += 1
    rule.walkDecls(declaration => { values.set(declaration.prop, declaration.value) })
  })
  expect(ruleCount).toBeGreaterThan(0)
  return values
}

describe('GcSurface', () => {
  it('renders a raised div without padding by default', () => {
    const wrapper = mount(GcSurface, { slots: { default: '<span data-child>content</span>' } })
    expect(wrapper.element.tagName).toBe('DIV')
    expect(wrapper.classes()).toEqual(expect.arrayContaining(['gc-surface', 'gc-surface--raised', 'gc-surface--padding-none']))
    expect(wrapper.find('[data-child]').text()).toBe('content')
  })

  it('renders every tone and padding with a semantic tag', () => {
    expect(TONES.length * PADDINGS.length).toBeGreaterThan(0)
    for (const tone of TONES) for (const padding of PADDINGS) {
      const wrapper = mount(GcSurface, { props: { as: 'section', tone, padding } })
      expect(wrapper.element.tagName).toBe('SECTION')
      expect(wrapper.classes()).toEqual(expect.arrayContaining([`gc-surface--${tone}`, `gc-surface--padding-${padding}`]))
    }
  })

  it('renders the island variant and exposes its element', () => {
    const wrapper = mount(GcSurface, { props: { as: 'aside', variant: 'island' } })
    expect(wrapper.element.tagName).toBe('ASIDE')
    expect(wrapper.classes()).toContain('gc-surface--island')
    expect(wrapper.vm.getElement()).toBe(wrapper.element)
  })

  it('forwards attributes and merges classes', () => {
    const wrapper = mount(GcSurface, { attrs: { class: 'custom', 'data-ui': 'surface', role: 'status' } })
    expect(wrapper.classes()).toContain('custom')
    expect(wrapper.attributes('data-ui')).toBe('surface')
    expect(wrapper.attributes('role')).toBe('status')
  })

  it('stacks shared menu items vertically at full width', () => {
    const styles = componentStyles(SURFACE_PATH)
    const surface = declarations(styles, MENU_SURFACE_SELECTOR)
    const item = declarations(styles, MENU_ITEM_SELECTOR)
    expect(surface.get('display')).toBe('flex')
    expect(surface.get('flex-direction')).toBe('column')
    expect(item.get('width')).toBe('100%')
  })

  it('dims native and aria-disabled menu items with the theme token', () => {
    const styles = componentStyles(SURFACE_PATH)
    const itemStyles = componentStyles(MENU_ITEM_PATH)
    const tokens = parseCss(readFileSync(resolve(process.cwd(), TOKENS_PATH), 'utf8'))
    expect(declarations(tokens, ':root').has(DIMMED_TOKEN)).toBe(true)
    expect(declarations(styles, DISABLED_MENU_ITEM_SELECTOR).get('opacity')).toBe(`var(${DIMMED_TOKEN})`)
    expect(declarations(styles, UNAVAILABLE_MENU_ITEM_SELECTOR).get('opacity')).toBe(`var(${DIMMED_TOKEN})`)
    expect(declarations(itemStyles, DISABLED_ATOM_SELECTOR).get('opacity')).toBe(`var(${DIMMED_TOKEN})`)
    expect(declarations(itemStyles, UNAVAILABLE_ATOM_SELECTOR).get('opacity')).toBe(`var(${DIMMED_TOKEN})`)
  })
})
