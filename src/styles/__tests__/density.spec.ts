import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { parse as parseCss, type Root } from 'postcss'
import { describe, expect, it } from 'vitest'
import { parse as parseSfc } from 'vue/compiler-sfc'

const TOKENS_PATH = 'src/styles/tokens.css'
const SHELL_PATH = 'src/components/templates/GcAppShell.vue'
const ROOT_SELECTOR = ':root'
const COMPACT_SELECTOR = "[data-gc-density='compact']"
const REQUIRED_SHELL_TOKENS = new Set([
  '--gc-shell-topbar-padding-x',
  '--gc-shell-statusbar-padding-x',
  '--gc-shell-rail-item-padding-y',
  '--gc-shell-rail-bottom-padding',
  '--gc-shell-tab-padding-x',
  '--gc-shell-tab-member-padding-x',
])
const TOPBAR_HEIGHT = '--gc-shell-topbar-height'
const NATIVE_INSET = '--gc-shell-native-controls-inset'
const TOPBAR_PADDING = '--gc-shell-topbar-padding-x'
const NATIVE_TOOLBAR_HEIGHT_PX = 52
const MINIMUM_NATIVE_INSET_PX = 72

function declarations(root: Root, selector: string): Map<string, string> {
  const values = new Map<string, string>()
  root.walkRules(selector, (rule) => {
    rule.walkDecls((declaration) => { values.set(declaration.prop, declaration.value) })
  })
  if (values.size === 0) throw new Error(`Missing declarations for ${selector}`)
  return values
}

function required(values: Map<string, string>, name: string): string {
  const value = values.get(name)
  if (value === undefined) throw new Error(`Missing ${name}`)
  return value
}

function pixels(values: Map<string, string>, name: string): number {
  let value = required(values, name)
  const visited = new Set<string>()
  while (value.startsWith('var(')) {
    if (visited.has(value)) throw new Error(`Cyclic token ${name}`)
    visited.add(value)
    value = required(values, value.slice(4, -1))
  }
  if (!/^\d+(?:\.\d+)?px$/.test(value)) throw new Error(`Invalid size for ${name}: ${value}`)
  return Number.parseFloat(value)
}

function densityTokens() {
  const css = parseCss(readFileSync(resolve(TOKENS_PATH), 'utf8'))
  const comfortable = declarations(css, ROOT_SELECTOR)
  const overrides = declarations(css, COMPACT_SELECTOR)
  return { comfortable, overrides, compact: new Map([...comfortable, ...overrides]) }
}

describe('shell density tokens', () => {
  it('shrinks compact shell spacing while retaining the native toolbar dimensions', () => {
    const { comfortable, overrides, compact } = densityTokens()
    const shellOverrides = [...overrides.keys()].filter((name) => name.startsWith('--gc-shell-'))
    expect(shellOverrides.length).toBeGreaterThanOrEqual(REQUIRED_SHELL_TOKENS.size)
    expect(shellOverrides).toEqual(expect.arrayContaining([...REQUIRED_SHELL_TOKENS]))
    for (const name of shellOverrides) {
      if (name === TOPBAR_PADDING) expect(pixels(compact, name)).toBe(pixels(comfortable, name))
      else expect(pixels(compact, name)).toBeLessThan(pixels(comfortable, name))
    }
    expect(pixels(comfortable, TOPBAR_HEIGHT)).toBe(NATIVE_TOOLBAR_HEIGHT_PX)
    expect(pixels(compact, TOPBAR_HEIGHT)).toBe(NATIVE_TOOLBAR_HEIGHT_PX)
    expect(pixels(comfortable, NATIVE_INSET)).toBeGreaterThanOrEqual(MINIMUM_NATIVE_INSET_PX)
    expect(pixels(compact, NATIVE_INSET)).toBe(pixels(comfortable, NATIVE_INSET))
  })

  it('reserves the native control inset independently from the navigation rail width', () => {
    const { descriptor } = parseSfc(readFileSync(resolve(SHELL_PATH), 'utf8'))
    expect(descriptor.styles.length).toBeGreaterThan(0)
    const styles = parseCss(descriptor.styles.map((style) => style.content).join('\n'))
    const titlebar = declarations(styles, '.shell-titlebar')
    const macos = declarations(styles, '.shell-titlebar.shell-macos')
    expect(required(titlebar, 'height')).toBe(`var(${TOPBAR_HEIGHT})`)
    expect(required(macos, 'padding-left')).toBe(`var(${NATIVE_INSET})`)
  })
})
