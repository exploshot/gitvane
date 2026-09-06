import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { describe, expect, it } from 'vitest'

const TOKENS_PATH = 'src/styles/tokens.css'
const ROOT_SELECTOR = ':root'
const COMPACT_SELECTOR = "[data-gc-density='compact']"
const MINIMUM_SHELL_TOKEN_POPULATION = 10

function tokensCss(): string {
  return readFileSync(resolve(process.cwd(), TOKENS_PATH), 'utf8')
}

function blockBody(css: string, selector: string): string {
  const start = css.indexOf(`${selector} {`)
  if (start === -1) throw new Error(`Missing ${selector} block in ${TOKENS_PATH}`)
  const open = css.indexOf('{', start)
  const close = css.indexOf('}', open)
  if (close === -1) throw new Error(`Unterminated ${selector} block in ${TOKENS_PATH}`)
  return css.slice(open + 1, close)
}

function sizeTokensByName(css: string): Map<string, number> {
  const sizes = new Map<string, number>()
  const pattern = /--gc-size-([\w.]+):\s*(\d+(?:\.\d+)?)px/g
  for (const match of css.matchAll(pattern)) {
    const [, name, value] = match
    if (name !== undefined && value !== undefined) sizes.set(name, Number(value))
  }
  return sizes
}

function shellChromeTokens(body: string, sizes: Map<string, number>): Map<string, number> {
  const tokens = new Map<string, number>()
  const pattern = /(--gc-shell-[\w-]+):\s*var\(--gc-size-([\w.]+)\)/g
  for (const match of body.matchAll(pattern)) {
    const [, name, sizeToken] = match
    if (name === undefined || sizeToken === undefined) continue
    const px = sizes.get(sizeToken)
    if (px === undefined) throw new Error(`Missing --gc-size-${sizeToken} referenced by ${name}`)
    tokens.set(name, px)
  }
  return tokens
}

describe('shell density tokens', () => {
  it('shrinks every shell chrome token under compact density relative to the comfortable default', () => {
    const css = tokensCss()
    const sizes = sizeTokensByName(css)
    const comfortable = shellChromeTokens(blockBody(css, ROOT_SELECTOR), sizes)
    const compact = shellChromeTokens(blockBody(css, COMPACT_SELECTOR), sizes)

    expect(comfortable.size).toBeGreaterThanOrEqual(MINIMUM_SHELL_TOKEN_POPULATION)
    expect(compact.size).toBe(comfortable.size)

    for (const [name, comfortablePx] of comfortable) {
      const compactPx = compact.get(name)
      if (compactPx === undefined) throw new Error(`Compact density override is missing ${name}`)
      expect(compactPx).toBeLessThan(comfortablePx)
    }
  })
})
