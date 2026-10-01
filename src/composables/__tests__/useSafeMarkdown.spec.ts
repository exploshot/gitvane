import { describe, expect, it } from 'vitest'

import { renderSafeMarkdown, SAFE_MARKDOWN_MAX_SOURCE_BYTES } from '@/composables/useSafeMarkdown'

describe('renderSafeMarkdown', () => {
  it('escapes hostile HTML and renders safe links', () => {
    const rendered = renderSafeMarkdown('<script>alert(1)</script> [ok](https://example.com)')
    expect(rendered).not.toContain('<script>')
    expect(rendered).toContain('<a href="https://example.com"')
  })

  it('drops an unsafe link protocol instead of rendering it', () => {
    const rendered = renderSafeMarkdown('[click](javascript:alert(1))')
    expect(rendered).not.toContain('<a ')
  })

  it('rejects input whose UTF-8 size exceeds the rendering bound', () => {
    const oversized = 'é'.repeat(Math.ceil((SAFE_MARKDOWN_MAX_SOURCE_BYTES + 1) / 2))
    expect(new TextEncoder().encode(oversized).length).toBeGreaterThan(SAFE_MARKDOWN_MAX_SOURCE_BYTES)
    expect(renderSafeMarkdown(oversized)).toBe('')
  })

  it('stays fast on a pathological body of unmatched brackets (NGG-232 H2)', () => {
    const pathological = '['.repeat(60000)
    const start = performance.now()
    renderSafeMarkdown(pathological)
    const elapsed = performance.now() - start
    expect(elapsed).toBeLessThan(1000)
  })

  it('memoizes repeated renders of the same body', () => {
    const body = 'some **bold** text with a [link](https://example.com)'
    const first = renderSafeMarkdown(body)
    const second = renderSafeMarkdown(body)
    expect(second).toBe(first)
  })
})
