import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { parse as parseCss, type Root } from 'postcss'
import { describe, expect, it } from 'vitest'

const TOKENS_PATH = 'src/styles/tokens.css'
const ROOT_SELECTOR = ':root'
const LIGHT_SELECTOR = ":root[data-gc-theme='light']"
const REQUIRED_THEME_TOKENS = ['--gc-bg', '--gc-panel', '--gc-tx', '--gc-diff-surface']

function declarations(root: Root, selector: string): Map<string, string> {
  const values = new Map<string, string>()
  root.walkRules(selector, rule => {
    rule.walkDecls(declaration => { values.set(declaration.prop, declaration.value) })
  })
  if (values.size === 0) throw new Error(`Missing declarations for ${selector}`)
  return values
}

describe('appearance theme tokens', () => {
  it('provides light surface and text tokens while preserving the dark defaults', () => {
    const tokens = parseCss(readFileSync(resolve(TOKENS_PATH), 'utf8'))
    const dark = declarations(tokens, ROOT_SELECTOR)
    const light = declarations(tokens, LIGHT_SELECTOR)
    const themedTokens = [...light.keys()].filter(token => REQUIRED_THEME_TOKENS.includes(token))
    expect(themedTokens.length).toBeGreaterThan(0)
    expect(themedTokens.length).toBeGreaterThanOrEqual(REQUIRED_THEME_TOKENS.length)
    for (const token of REQUIRED_THEME_TOKENS) {
      expect(light.get(token)).toBeDefined()
      expect(light.get(token)).not.toBe(dark.get(token))
    }
    expect(light.get('color-scheme')).toBe('light')
    expect(declarations(tokens, ":root[data-gc-theme='dark']").get('color-scheme')).toBe('dark')
  })
})
