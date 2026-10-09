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

  it('preserves and escapes full prose when UTF-8 bytes exceed the rich markdown bound', () => {
    const oversized = `${'é'.repeat(Math.ceil((SAFE_MARKDOWN_MAX_SOURCE_BYTES + 1) / 2))}\n<script>alert(1)</script> End of body`
    expect(new TextEncoder().encode(oversized).length).toBeGreaterThan(SAFE_MARKDOWN_MAX_SOURCE_BYTES)
    const rendered = renderSafeMarkdown(oversized)
    expect(rendered).toContain(`${'é'.repeat(Math.ceil((SAFE_MARKDOWN_MAX_SOURCE_BYTES + 1) / 2))}<br>&lt;script&gt;alert(1)&lt;/script&gt; End of body`)
    expect(rendered).not.toContain('<script>')
  })

  it('preserves the tail when character count exceeds the rich markdown bound', () => {
    const oversized = `${'a'.repeat(SAFE_MARKDOWN_MAX_SOURCE_BYTES)} End of body`
    expect(oversized.length).toBeGreaterThan(SAFE_MARKDOWN_MAX_SOURCE_BYTES)
    expect(renderSafeMarkdown(oversized)).toContain(oversized)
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
