import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { parse } from 'postcss'
import { describe, expect, it } from 'vitest'

type Rgb = readonly [number, number, number]
const SURFACES = ['--gc-bg', '--gc-panel', '--gc-elev', '--gc-elev2', '--gc-rail', '--gc-topbar', '--gc-diff-surface']
const MINIMUM_CONTRAST = 4.5

function color(value: string): Rgb {
  if (!/^#[a-f\d]{6}$/i.test(value)) throw new Error(`Unsupported opaque color: ${value}`)
  return [Number.parseInt(value.slice(1, 3), 16), Number.parseInt(value.slice(3, 5), 16), Number.parseInt(value.slice(5, 7), 16)]
}

function luminance([red, green, blue]: Rgb): number {
  const linear = (channel: number) => {
    const normalized = channel / 255
    return normalized <= 0.04045 ? normalized / 12.92 : ((normalized + 0.055) / 1.055) ** 2.4
  }
  return linear(red) * 0.2126 + linear(green) * 0.7152 + linear(blue) * 0.0722
}

function contrast(foreground: Rgb, background: Rgb): number {
  const values = [luminance(foreground), luminance(background)]
  return (Math.max(...values) + 0.05) / (Math.min(...values) + 0.05)
}

describe('repository metadata contrast', () => {
  it('keeps default tertiary text readable on every base and selected repository surface', () => {
    const stylesheet = parse(readFileSync(resolve(process.cwd(), 'src/styles/tokens.css'), 'utf8'))
    const tokens = new Map<string, string>()
    stylesheet.walkRules(':root', rule => { rule.walkDecls(declaration => { tokens.set(declaration.prop, declaration.value) }) })
    const token = (name: string): string => {
      const value = tokens.get(name)
      if (value === undefined) throw new Error(`Missing default token: ${name}`)
      return value
    }
    const backgrounds = [...tokens].filter(([name]) => SURFACES.includes(name))
    expect(backgrounds).toHaveLength(7)
    const foreground = color(token('--gc-tx3'))
    const accent = token('--gc-acbg').match(/^rgba\((\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/)
    if (accent === null) throw new Error('Selection background must be a supported RGBA color')
    const red = Number(accent[1])
    const green = Number(accent[2])
    const blue = Number(accent[3])
    const alpha = Number(accent[4])
    for (const [name, value] of backgrounds) {
      const background = color(value)
      const selected: Rgb = [
        red * alpha + background[0] * (1 - alpha),
        green * alpha + background[1] * (1 - alpha),
        blue * alpha + background[2] * (1 - alpha),
      ]
      expect(contrast(foreground, background), name).toBeGreaterThanOrEqual(MINIMUM_CONTRAST)
      expect(contrast(foreground, selected), `${name} selected`).toBeGreaterThanOrEqual(MINIMUM_CONTRAST)
    }
  })
})
