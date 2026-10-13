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

  it('keeps escaped Jira Markdown syntax literal while rendering ADF marks', () => {
    const rendered = renderSafeMarkdown('\\*literal\\* \\[link\\]\\(https\\:\\/\\/example\\.com\\) \\`code\\` **bold**')
    expect(rendered).toContain('&#42;literal&#42;')
    expect(rendered).toContain('&#91;link&#93;')
    expect(rendered).toContain('&#96;code&#96;')
    expect(rendered).toContain('<strong>bold</strong>')
    expect(rendered).not.toContain('<a ')
    expect(rendered).not.toContain('<code>')
    expect(rendered.match(/<strong>/g)).toHaveLength(1)
    expect(renderSafeMarkdown('`**literal** [link](https://example.com)`'))
      .toContain('<code>&#42;&#42;literal&#42;&#42; &#91;link&#93;&#40;https://example.com&#41;</code>')
  })

  it('renders the NGG-1813 Jira nested-list fixture as nested list elements', () => {
    const fixture = '- Parent\n  3. Child\n     - Grandchild\n  4. Sibling child\n- Other'
    const container = document.createElement('div')
    container.innerHTML = renderSafeMarkdown(fixture)

    const outer = container.querySelector('ul')
    expect(outer?.children).toHaveLength(2)
    expect(outer?.children[0]?.tagName).toBe('LI')
    expect(outer?.children[0]?.firstChild?.textContent).toBe('Parent')
    expect(outer?.children[1]?.textContent).toBe('Other')

    const ordered = outer?.children[0]?.querySelector('ol')
    expect(ordered?.parentElement).toBe(outer?.children[0])
    expect(ordered?.getAttribute('start')).toBe('3')
    expect(ordered?.children).toHaveLength(2)
    expect(ordered?.children[0]?.firstChild?.textContent).toBe('Child')
    expect(ordered?.children[1]?.textContent).toBe('Sibling child')

    const inner = ordered?.children[0]?.querySelector('ul')
    expect(inner?.parentElement).toBe(ordered?.children[0])
    expect(inner?.children).toHaveLength(1)
    expect(inner?.children[0]?.textContent).toBe('Grandchild')
    expect(container.querySelector('br')).toBeNull()
  })

  it('keeps a parent continuation inside its item after closing a child list', () => {
    const container = document.createElement('div')
    container.innerHTML = renderSafeMarkdown('- Parent\n  - Child\n  parent continuation')

    expect(Array.from(container.children, child => child.tagName)).toEqual(['UL'])
    const parent = container.querySelector('ul > li')
    expect(parent?.firstChild?.textContent).toBe('Parent')
    expect(parent?.querySelector('ul > li')?.textContent).toBe('Child')
    expect(Array.from(parent?.children ?? [], child => child.tagName)).toEqual(['UL', 'BR'])
    expect(parent?.lastChild?.textContent).toBe('parent continuation')
  })

  it('treats a marker short of parent content indentation as a sibling', () => {
    const container = document.createElement('div')
    container.innerHTML = renderSafeMarkdown('- Parent\n - Peer')

    const outer = container.querySelector('ul')
    expect(outer?.children).toHaveLength(2)
    expect(Array.from(outer?.children ?? [], child => child.textContent)).toEqual(['Parent', 'Peer'])
    expect(outer?.querySelector('li ul')).toBeNull()
  })

  it('keeps prose beside mixed lists and escapes HTML inside list items', () => {
    const container = document.createElement('div')
    container.innerHTML = renderSafeMarkdown('Before\n1. **First**\n2. [safe](https://example.com)\nAfter\n\n- <img src=x onerror=alert(1)>')

    expect(Array.from(container.children, child => child.tagName)).toEqual(['P', 'OL', 'P', 'UL'])
    expect(container.querySelector('ol > li > strong')?.textContent).toBe('First')
    expect(container.querySelector('ol > li > a')?.getAttribute('href')).toBe('https://example.com')
    expect(container.querySelector('ul > li')?.textContent).toBe('<img src=x onerror=alert(1)>')
    expect(container.querySelector('img')).toBeNull()
  })

  it('keeps an escaped list marker literal', () => {
    expect(renderSafeMarkdown('\\- Literal\n- Actual')).toBe('<p>&#45; Literal</p><ul class="list-disc pl-gc-16"><li>Actual</li></ul>')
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
