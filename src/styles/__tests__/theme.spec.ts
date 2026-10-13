import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { parse as parseCss, type Root } from 'postcss'
import { describe, expect, it } from 'vitest'
import { ACCENT_OPTIONS } from '@/constants/settings'
import { BUTTON_VARIANTS } from '@/constants/shell'

const TOKENS_PATH = 'src/styles/tokens.css'
const ROOT_SELECTOR = ':root'
const LIGHT_SELECTOR = ":root[data-gc-theme='light']"
const REQUIRED_THEME_TOKENS = ['--gc-bg', '--gc-panel', '--gc-tx', '--gc-diff-surface']
const MINIMUM_CONTRAST = 4.5

type Rgb = readonly [number, number, number]

function rgb(value: string): Rgb {
  if (!/^#[a-f\d]{6}$/i.test(value)) throw new Error(`Unsupported color: ${value}`)
  return [Number.parseInt(value.slice(1, 3), 16), Number.parseInt(value.slice(3, 5), 16), Number.parseInt(value.slice(5, 7), 16)]
}

function luminance(color: Rgb): number {
  const linear = (channel: number) => {
    const normalized = channel / 255
    return normalized <= 0.04045 ? normalized / 12.92 : ((normalized + 0.055) / 1.055) ** 2.4
  }
  const [red, green, blue] = color
  return linear(red) * 0.2126 + linear(green) * 0.7152 + linear(blue) * 0.0722
}

function contrast(foreground: Rgb, background: Rgb): number {
  const values = [luminance(foreground), luminance(background)]
  return (Math.max(...values) + 0.05) / (Math.min(...values) + 0.05)
}

function required(tokens: Map<string, string>, name: string): string {
  const value = tokens.get(name)
  if (value === undefined) throw new Error(`Missing token: ${name}`)
  return value
}

function tokenColor(tokens: Map<string, string>, name: string): Rgb {
  const value = required(tokens, name)
  const reference = value.match(/^var\((--[\w-]+)\)$/)
  if (reference === null) return rgb(value)
  const key = reference[1]
  if (key === undefined) throw new Error(`Missing color reference: ${name}`)
  return rgb(required(tokens, key))
}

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

  it('keeps every accent at WCAG AA for text, actions and selected surfaces in both themes', () => {
    const stylesheet = parseCss(readFileSync(resolve(TOKENS_PATH), 'utf8'))
    const defaults = declarations(stylesheet, ROOT_SELECTOR)
    const light = declarations(stylesheet, LIGHT_SELECTOR)
    expect(ACCENT_OPTIONS).toHaveLength(5)
    const combinations = ['dark', 'light'].flatMap(theme => ACCENT_OPTIONS.map(option => ({ theme, accent: option.value })))
    expect(combinations).toHaveLength(10)
    for (const { theme, accent } of combinations) {
      const tokens = new Map(defaults)
      if (theme === 'light') for (const [name, value] of light) tokens.set(name, value)
      if (accent !== 'violet') {
        for (const [name, value] of declarations(stylesheet, `:root[data-gc-accent='${accent}']`)) tokens.set(name, value)
        if (theme === 'light') {
          for (const [name, value] of declarations(stylesheet, `:root[data-gc-theme='light'][data-gc-accent='${accent}']`)) tokens.set(name, value)
        }
      }
      const label = `${theme} ${accent}`
      const background = tokenColor(tokens, '--gc-elev2')
      const accentColor = tokenColor(tokens, '--gc-ac')
      const tint = required(tokens, '--gc-acbg').match(/^rgba\((\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/)
      if (tint === null) throw new Error(`${label}: unsupported selection tint`)
      const alpha = Number(tint[4])
      const selected: Rgb = [
        Number(tint[1]) * alpha + background[0] * (1 - alpha),
        Number(tint[2]) * alpha + background[1] * (1 - alpha),
        Number(tint[3]) * alpha + background[2] * (1 - alpha),
      ]
      expect(contrast(tokenColor(tokens, '--gc-ac2'), background), `${label} accent text`).toBeGreaterThanOrEqual(MINIMUM_CONTRAST)
      expect(contrast(tokenColor(tokens, '--gc-on-accent'), accentColor), `${label} action`).toBeGreaterThanOrEqual(MINIMUM_CONTRAST)
      expect(contrast(tokenColor(tokens, '--gc-tx3'), selected), `${label} selected text`).toBeGreaterThanOrEqual(MINIMUM_CONTRAST)
    }
  })

  it('uses the accessible accent foreground on every solid accent action', () => {
    const controls = [
      'src/components/organisms/GcRemoteConnectDialog.vue',
      'src/components/organisms/GcFeedbackButton.vue',
      'src/components/molecules/GcStackSubmissionPreview.vue',
      'src/components/molecules/GcConfirmationDialog.vue',
    ].map(path => readFileSync(resolve(path), 'utf8'))
    const solidAccentControls = controls.flatMap(source => source.match(/<GcButton\b[^>]*\bvariant="primary"/g) ?? [])
    expect(solidAccentControls.length).toBeGreaterThanOrEqual(4)
    expect(BUTTON_VARIANTS.primary).toContain('bg-ac')
    expect(BUTTON_VARIANTS.primary).toContain('text-on-accent')
  })

  it('changes only padding tokens for compact and spacious density', () => {
    const files = ['src/styles/tokens.css', 'src/styles/settings.css']
    const overrides: string[] = []
    for (const file of files) {
      const stylesheet = parseCss(readFileSync(resolve(file), 'utf8'))
      stylesheet.walkRules(rule => {
        if (!/data-gc-density='(compact|spacious)'/.test(rule.selector)) return
        rule.walkDecls(declaration => { overrides.push(declaration.prop) })
      })
    }
    expect(overrides.length).toBeGreaterThanOrEqual(14)
    expect(overrides.every(name => name.includes('padding'))).toBe(true)
  })

  it('applies the font and readable width tokens to settings and agent reading surfaces', () => {
    const tokens = parseCss(readFileSync(resolve(TOKENS_PATH), 'utf8'))
    const settings = parseCss(readFileSync(resolve('src/styles/settings.css'), 'utf8'))
    const agents = readFileSync(resolve('src/components/views/GcAgentsView.vue'), 'utf8')
    expect(declarations(tokens, 'body').get('font-size')).toBe('var(--gc-ui-font-size)')
    expect(declarations(settings, '.gc-settings-label').get('font-size')).toContain('--gc-ui-font-offset')
    expect(declarations(settings, '.agents-detail > *').get('max-width')).toBe('var(--gc-content-max-width)')
    const agentFontRules = [...agents.matchAll(/font-size: ([^;}]+)/g)].map(match => match[1] ?? '')
    expect(agentFontRules.length).toBeGreaterThan(0)
    expect(agentFontRules.every(value => value.includes('--gc-ui-font-offset'))).toBe(true)
    expect(declarations(tokens, ":root[data-gc-content-width='readable']").get('--gc-content-max-width')).toBe('42rem')
  })

  it('scales every Tailwind UI text size without changing dimension tokens', () => {
    const config = readFileSync(resolve('tailwind.config.ts'), 'utf8')
    const fontSizes = config.match(/fontSize: \{([^}]+)\}/)?.[1]
    if (fontSizes === undefined) throw new Error('Missing UI text size scale')
    const values = [...fontSizes.matchAll(/'gc-[\d_]+': '([^']+)'/g)].map(match => match[1])
    expect(values).toHaveLength(12)
    expect(values.every(value => value?.includes('--gc-ui-font-offset'))).toBe(true)
    expect(config).toContain("'gc-28': 'var(--gc-size-28)'")
  })
})
