import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { parse as parseCss } from 'postcss'
import type { Root } from 'postcss'
import { describe, expect, it } from 'vitest'
import { parse as parseSfc } from 'vue/compiler-sfc'

const TOKENS_PATH = 'src/styles/tokens.css'
const SHELL_PATH = 'src/components/templates/GcAppShell.vue'
const REPOSITORY_VIEW_PATH = 'src/components/views/GcRepositoryView.vue'

function declarations(root: Root, selector: string): Map<string, string> {
  const values = new Map<string, string>()
  root.walkRules((rule) => {
    if (!rule.selector.split(',').map((entry) => entry.trim()).includes(selector)) return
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

function componentStyles(path: string): Root {
  const { descriptor } = parseSfc(readFileSync(resolve(path), 'utf8'))
  expect(descriptor.styles.length).toBeGreaterThan(0)
  return parseCss(descriptor.styles.map((style) => style.content).join('\n'))
}

describe('app shell scroll containment', () => {
  it('clamps the document roots and shell to the viewport', () => {
    const tokens = parseCss(readFileSync(resolve(TOKENS_PATH), 'utf8'))
    for (const selector of ['html', 'body', '#app']) {
      const root = declarations(tokens, selector)
      expect(required(root, 'box-sizing')).toBe('border-box')
      expect(required(root, 'height')).toBe('100%')
      expect(required(root, 'overflow')).toBe('hidden')
      expect(required(root, 'overscroll-behavior')).toBe('none')
    }

    const shell = declarations(componentStyles(SHELL_PATH), '.app-shell')
    expect(required(shell, 'position')).toBe('fixed')
    expect(required(shell, 'inset')).toBe('0')
    expect(required(shell, 'height')).toBe('100%')
    expect(required(shell, 'min-height')).toBe('0')
    expect(required(shell, 'overflow')).toBe('hidden')
  })

  it('allows inner scroll regions to chain and prevents repository columns from scrolling vertically', () => {
    const tokens = parseCss(readFileSync(resolve(TOKENS_PATH), 'utf8'))
    const universal = declarations(tokens, '*')
    expect(universal.size).toBeGreaterThan(0)
    expect(universal.has('overscroll-behavior')).toBe(false)

    const repository = declarations(componentStyles(REPOSITORY_VIEW_PATH), '.repo-columns')
    expect(required(repository, 'overflow-x')).toBe('auto')
    expect(required(repository, 'overflow-y')).toBe('hidden')
  })
})
