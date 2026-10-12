import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { parse as parseVue } from '@vue/compiler-sfc'
import { parse as parseCss } from 'postcss'
import { describe, expect, it } from 'vitest'

function declarations(path: string, selector: string): Record<string, string> {
  const { descriptor, errors } = parseVue(readFileSync(resolve(path), 'utf8'))
  expect(errors).toHaveLength(0)
  expect(descriptor.styles.length).toBeGreaterThan(0)
  const stylesheet = parseCss(descriptor.styles.map(style => style.content).join('\n'))
  const matches: Record<string, string>[] = []
  stylesheet.walkRules(rule => {
    if (!rule.selector.split(',').some(part => part.trim() === selector) || rule.parent !== stylesheet) return
    const values: Record<string, string> = {}
    rule.walkDecls(declaration => { values[declaration.prop] = declaration.value })
    matches.push(values)
  })
  expect(matches.length).toBeGreaterThan(0)
  expect(matches).toHaveLength(1)
  return matches[0]!
}

describe('review plan side panel layout', () => {
  it('bounds the panel to its workspace and scrolls the full route', () => {
    const panel = 'src/components/organisms/GcReviewAnalysisPanel.vue'
    const workspace = 'src/components/organisms/GcReviewWorkspaceContent.vue'
    expect(declarations(workspace, '.review-workspace-main')['min-height']).toBe('0')
    expect(declarations(panel, '.review-analysis-panel').height).toBe('100%')
    expect(declarations(panel, '.review-analysis-panel')['max-height']).toBe('100dvh')
    expect(declarations(panel, '.review-analysis-panel')['min-height']).toBe('0')
    expect(declarations(panel, '.review-analysis-panel')['overflow-y']).toBe('auto')
    expect(declarations(panel, '.review-analysis-panel > *').flex).toBe('none')
    expect(declarations(panel, '.review-analysis-files')['overflow-y']).toBeUndefined()
    expect(declarations(panel, '.review-analysis-files--virtual')['overflow-y']).toBe('auto')
  })

  it('leaves normal rail content in the panel body and bounds virtual lists', () => {
    const rail = 'src/components/organisms/GcReviewStackRail.vue'
    expect(declarations(rail, '.review-stack-list')['overflow-y']).toBeUndefined()
    expect(declarations(rail, '.review-stack-list--virtual')['overflow-y']).toBe('auto')
    expect(declarations(rail, '.review-stack-files')['overflow-y']).toBeUndefined()
    expect(declarations(rail, '.review-stack-files--virtual')['overflow-y']).toBe('auto')
  })

  it('pads the unavailable hint with section spacing and muted body text', () => {
    const hint = declarations('src/components/molecules/GcOwnershipGaps.vue', '.review-analysis-inline-hint')
    expect(hint.padding).toBe('var(--gc-size-10) var(--gc-size-12)')
    expect(hint.color).toBe('var(--gc-tx3)')
    expect(hint['font-size']).toBe('var(--gc-size-11)')
  })

  it('shrinks directory text before the basename', () => {
    const rail = 'src/components/organisms/GcReviewStackRail.vue'
    const directory = declarations(rail, '.review-stack-file-directory')
    const basename = declarations(rail, '.review-stack-file-basename')
    expect(directory.flex).toBe('0 1 auto')
    expect(directory['min-width']).toBe('0')
    expect(basename.flex).toBe('none')
    expect(basename['max-width']).toBe('100%')
  })
})
