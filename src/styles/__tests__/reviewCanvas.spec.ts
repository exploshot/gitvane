import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { parse as parseCss } from 'postcss'
import type { Root } from 'postcss'
import { describe, expect, it } from 'vitest'
import { parse as parseSfc } from 'vue/compiler-sfc'

const COMPONENT_PATH = 'src/components/organisms/GcReviewConstellation.vue'
const TOKENS_PATH = 'src/styles/tokens.css'
const MINIMUM_GRAPHIC_CONTRAST = 3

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

function componentStyles(): Root {
  const { descriptor } = parseSfc(readFileSync(resolve(COMPONENT_PATH), 'utf8'))
  expect(descriptor.styles.length).toBeGreaterThan(0)
  return parseCss(descriptor.styles.map((style) => style.content).join('\n'))
}

function resolveColor(value: string, tokens: Map<string, string>): string {
  const visited = new Set<string>()
  while (value.startsWith('var(')) {
    if (visited.has(value)) throw new Error(`Cyclic color ${value}`)
    visited.add(value)
    value = required(tokens, value.slice(4, -1))
  }
  if (!/^#[0-9a-f]{6}$/i.test(value)) throw new Error(`Unsupported color ${value}`)
  return value
}

function luminance(color: string): number {
  const channels = [1, 3, 5].map((offset) => {
    const channel = Number.parseInt(color.slice(offset, offset + 2), 16) / 255
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4
  })
  const [red, green, blue] = channels
  if (red === undefined || green === undefined || blue === undefined) throw new Error('Missing RGB channel')
  return red * 0.2126 + green * 0.7152 + blue * 0.0722
}

describe('constellation graphics', () => {
  it('contains overflowing stack rows in a shrinking scroll region between fixed rail controls', () => {
    const styles = componentStyles()
    const rail = declarations(styles, '.review-rail')
    const stacks = declarations(styles, '.review-rail-stacks')
    const density = declarations(styles, '.review-rail-density')
    expect(required(rail, 'min-height')).toBe('0')
    expect(required(rail, 'flex-direction')).toBe('column')
    expect(required(stacks, 'min-height')).toBe('0')
    expect(required(stacks, 'flex')).toBe('1 1 auto')
    expect(required(stacks, 'overflow-y')).toBe('auto')
    expect(required(stacks, 'align-content')).toBe('start')
    expect(required(density, 'flex')).toBe('none')
  })

  it('docks the opaque minimap in the canvas without intercepting other controls', () => {
    const styles = componentStyles()
    const tokens = declarations(parseCss(readFileSync(resolve(TOKENS_PATH), 'utf8')), ':root')
    const minimap = declarations(styles, '.review-canvas-minimap-slot')
    expect(required(minimap, 'position')).toBe('absolute')
    expect(required(minimap, 'bottom')).toBe('var(--gc-size-10)')
    expect(required(minimap, 'right')).toBe('var(--gc-size-10)')
    expect(required(minimap, 'pointer-events')).toBe('auto')
    expect(resolveColor(required(minimap, 'background'), tokens)).toMatch(/^#[0-9a-f]{6}$/i)
  })

  it('keeps idle tree connectors at 3:1 contrast against the canvas and distinct from the active path', () => {
    const tokens = declarations(parseCss(readFileSync(resolve(TOKENS_PATH), 'utf8')), ':root')
    const styles = componentStyles()
    const edge = declarations(styles, '.review-constellation-relation-edge')
    const active = declarations(styles, '.review-constellation-relation-edge.active')
    const canvas = declarations(styles, '.review-canvas')
    const idleColor = resolveColor(required(edge, 'stroke'), tokens)
    const activeColor = resolveColor(required(active, 'stroke'), tokens)
    const background = resolveColor(required(canvas, 'background'), tokens)
    const light = Math.max(luminance(idleColor), luminance(background))
    const dark = Math.min(luminance(idleColor), luminance(background))
    expect((light + 0.05) / (dark + 0.05)).toBeGreaterThanOrEqual(MINIMUM_GRAPHIC_CONTRAST)
    expect(idleColor).not.toBe(activeColor)
    expect(edge.has('opacity')).toBe(false)
  })

  it('lets the common overview paint show through every mounted compact tile', () => {
    const styles = componentStyles()
    const tile = declarations(styles, '.review-canvas-tile')
    expect(required(tile, 'background')).toBe('transparent')
    expect(required(tile, 'border')).toBe('0')
    expect(required(tile, 'border-radius')).toBe('0')
  })
})
