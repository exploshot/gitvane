import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { mount } from '@vue/test-utils'
import { parse } from 'postcss'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it } from 'vitest'

import GcReviewCanvasCard from '@/components/molecules/GcReviewCanvasCard.vue'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import { REVIEW_FILE_TREE_PATH_SEPARATOR } from '@/constants/reviewFileTree'
import { reviewSection } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewAnchor, ReviewSection } from '@/types/generated/bindings'

const CARD_SOURCE = 'src/components/molecules/GcReviewCanvasCard.vue'
const NODE_CARD_SOURCE = 'src/components/molecules/GcReviewNodeCard.vue'
const TOKENS_SOURCE = 'src/styles/tokens.css'
const TITLE_LINES_TOKEN = /--gc-review-card-title-lines:\s*(\d+)/
const SINGLE_LINE = 1
const LONG_PATH = 'crates/dependency-insights/src/advisory/compare_dependencies_across_revisions.rs'
const LONG_TITLE = 'Defines compare_dependencies_across_revisions and rewires the twenty-seven callers reporting advisory drift'
const LONG_EXPLANATION = 'Comparison resolves every manifest through its workspace root before advisory matching, so a renamed crate no longer reports as incomparable.'
const OID = '4'.repeat(40)
const DIGEST = 'c'.repeat(64)

function anchor(): ReviewAnchor {
  return { filePath: LONG_PATH, side: 'new', lineStart: 12, lineEnd: 44, baseOid: OID, headOid: OID, contextHash: DIGEST, targetHash: DIGEST }
}

function section(): ReviewSection {
  return reviewSection({
    id: 'compare',
    title: LONG_TITLE,
    reviewPriority: 'primary',
    changeKind: 'runtime',
    explanation: LONG_EXPLANATION,
    changedLineRanges: [anchor()],
  })
}

function card() {
  return mount(GcReviewCanvasCard, { props: { section: section(), fileId: 'file-1', path: LONG_PATH, fullDetailAvailable: true } })
}

function sourceOf(path: string): string {
  return readFileSync(resolve(process.cwd(), path), 'utf8')
}

function ruleBody(source: string, selector: string): string {
  const start = source.indexOf(`${selector} {`)
  if (start === -1) throw new Error(`Missing ${selector} rule`)
  const close = source.indexOf('}', start)
  if (close === -1) throw new Error(`Unterminated ${selector} rule`)
  return source.slice(source.indexOf('{', start) + 1, close)
}

function titleLineAllowance(): number {
  const match = TITLE_LINES_TOKEN.exec(sourceOf(TOKENS_SOURCE))
  if (match?.[1] === undefined) throw new Error('Missing --gc-review-card-title-lines token')
  return Number(match[1])
}

beforeEach(() => setActivePinia(createPinia()))

describe('GcReviewCanvasCard typography', () => {
  it('clamps a long title over several lines and keeps the full text reachable as a tooltip', () => {
    const wrapper = card()
    const title = wrapper.get('.review-canvas-title')

    expect(title.text()).toBe(LONG_TITLE)
    expect(title.attributes('title')).toBe(LONG_TITLE)
    expect(wrapper.get('.review-canvas-surface').attributes('aria-label')).toContain(LONG_TITLE)

    const allowance = titleLineAllowance()
    expect(allowance).toBeGreaterThan(SINGLE_LINE)

    const titleRule = ruleBody(sourceOf(CARD_SOURCE), '.review-canvas-title')
    expect(titleRule.length).toBeGreaterThan(0)
    expect(titleRule).toContain('-webkit-line-clamp: var(--gc-review-card-title-lines)')
    expect(titleRule).toContain('word-break: normal')
    expect(titleRule).not.toContain('white-space: nowrap')

    const nodeTitleRule = ruleBody(sourceOf(NODE_CARD_SOURCE), '.review-node-title')
    expect(nodeTitleRule.length).toBeGreaterThan(0)
    expect(nodeTitleRule).toContain('-webkit-line-clamp: var(--gc-review-card-title-lines)')
    expect(nodeTitleRule).not.toContain('white-space: nowrap')
  })

  it('keeps the filename visible and breaks the directory path only between segments', () => {
    const wrapper = card()
    const segments = LONG_PATH.split(REVIEW_FILE_TREE_PATH_SEPARATOR)
    const filename = segments[segments.length - 1]
    const directories = segments.slice(0, -1)

    expect(directories.length).toBeGreaterThan(SINGLE_LINE)

    const basename = wrapper.get('.review-canvas-basename')
    expect(basename.text()).toBe(filename)
    expect(basename.attributes('title')).toBe(filename)

    const dirname = wrapper.get('.review-canvas-dirname')
    expect(dirname.attributes('title')).toBe(directories.join(REVIEW_FILE_TREE_PATH_SEPARATOR))
    expect(dirname.text()).toBe(directories.join(REVIEW_FILE_TREE_PATH_SEPARATOR))

    const rendered = wrapper.findAll('.review-canvas-dirname-segment')
    expect(rendered).toHaveLength(directories.length)
    for (const [index, node] of rendered.entries()) {
      const directory = directories[index]
      if (directory === undefined) throw new Error('Missing directory segment')
      expect(node.text()).toBe(index === 0 ? directory : `${REVIEW_FILE_TREE_PATH_SEPARATOR}${directory}`)
    }

    const dirnameRule = ruleBody(sourceOf(CARD_SOURCE), '.review-canvas-dirname')
    expect(dirnameRule.length).toBeGreaterThan(0)
    expect(dirnameRule).toContain('word-break: keep-all')
    expect(dirnameRule).not.toContain('text-overflow: ellipsis')
  })

  it('gives the explanation a tooltip and reads the long-diff action from the copy constants', () => {
    const wrapper = card()

    expect(wrapper.get('.review-canvas-explanation').attributes('title')).toBe(LONG_EXPLANATION)

    const button = wrapper.get('.review-canvas-open-detail')
    expect(button.attributes('aria-label')).toBe(REVIEW_DETAIL_PANE_COPY.openFullDiff)
    expect(button.attributes('title')).toBe(REVIEW_DETAIL_PANE_COPY.openFullDiff)
    expect(sourceOf(CARD_SOURCE)).not.toContain(`"${REVIEW_DETAIL_PANE_COPY.openFullDiff}"`)
  })
})

function declarationsOf(path: string, selector: string): Map<string, string> {
  const source = sourceOf(path)
  const styleStart = source.indexOf('<style scoped>')
  const css = styleStart < 0 ? source : source.slice(styleStart + '<style scoped>'.length, source.indexOf('</style>', styleStart))
  const declarations = new Map<string, string>()
  parse(css).walkRules((rule) => {
    if (rule.selector !== selector) return
    rule.walkDecls((declaration) => { declarations.set(declaration.prop, declaration.value) })
  })
  if (declarations.size === 0) throw new Error(`Missing CSS declarations for ${selector}`)
  return declarations
}

function luminance(hex: string): number {
  if (!/^#[0-9a-f]{6}$/i.test(hex)) throw new Error(`Expected an opaque RGB color: ${hex}`)
  const channels = [1, 3, 5].map((start) => {
    const channel = Number.parseInt(hex.slice(start, start + 2), 16) / 255
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4
  })
  const [red, green, blue] = channels
  if (red === undefined || green === undefined || blue === undefined) throw new Error('Missing RGB channels')
  return red * 0.2126 + green * 0.7152 + blue * 0.0722
}

describe('constellation contrast and containment regressions', () => {
  it('keeps small metadata at AA contrast and does not fade previously reviewed text', () => {
    const tokens = declarationsOf(TOKENS_SOURCE, ':root')
    const foreground = tokens.get('--gc-tx2')
    const background = tokens.get('--gc-elev')
    if (foreground === undefined || background === undefined) throw new Error('Missing card color tokens')
    expect((luminance(foreground) + 0.05) / (luminance(background) + 0.05)).toBeGreaterThanOrEqual(4.5)
    const wrapper = card()
    const metadata = wrapper.findAll('.review-canvas-anchors, .review-canvas-explanation, .review-canvas-dirname')
    expect(metadata.length).toBeGreaterThan(1)
    for (const element of metadata) {
      const selector = `.${element.classes()[0]}`
      expect(declarationsOf(CARD_SOURCE, selector).get('color')).toBe('var(--gc-tx2)')
    }
    expect(declarationsOf(CARD_SOURCE, ".review-canvas-card[data-review-mark='olderHead']").has('opacity')).toBe(false)
  })

  it('contains card content inside its allocated box without hiding the external step buttons', () => {
    const header = declarationsOf(CARD_SOURCE, '.review-canvas-header')
    expect(header.get('overflow')).toBe('hidden')
    expect(header.get('max-height')).toBe('100%')
    const wrapper = card()
    expect(wrapper.findAll('.review-canvas-step')).toHaveLength(2)
    expect(wrapper.get('.review-canvas-header').findAll('.review-canvas-step')).toHaveLength(0)
  })

  it('does not keep the idle canvas in a forced compositor layer', () => {
    const pan = declarationsOf('src/components/organisms/GcReviewConstellation.vue', '.review-canvas-pan')
    expect(pan.get('position')).toBe('absolute')
    expect(pan.has('will-change')).toBe(false)
  })
})
