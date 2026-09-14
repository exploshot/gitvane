const HTML_ESCAPES: Record<string, string> = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }
const SAFE_LINK_PROTOCOLS = ['http://', 'https://']
// see NGG-232 H2: bounded quantifiers cap backtracking on an unmatched opener
// (e.g. thousands of `[`) to O(n * bound) instead of the prior O(n^2) blowup.
const INLINE_SPAN_MAX = 2000
const LINK_LABEL_MAX = 300
const LINK_URL_MAX = 2000
const RENDER_CACHE_LIMIT = 500

const renderCache = new Map<string, string>()

function escapeHtml(value: string): string {
  return value.replace(/[&<>"']/g, (char) => HTML_ESCAPES[char] ?? char)
}

function isSafeUrl(url: string): boolean {
  return SAFE_LINK_PROTOCOLS.some((protocol) => url.startsWith(protocol))
}

function renderInline(escaped: string): string {
  return escaped
    .replace(new RegExp(`\`([^\`\\n]{1,${INLINE_SPAN_MAX}})\``, 'g'), '<code>$1</code>')
    .replace(new RegExp(`\\*\\*([^*\\n]{1,${INLINE_SPAN_MAX}})\\*\\*`, 'g'), '<strong>$1</strong>')
    .replace(new RegExp(`(?<!\\*)\\*([^*\\n]{1,${INLINE_SPAN_MAX}})\\*(?!\\*)`, 'g'), '<em>$1</em>')
    .replace(new RegExp(`\\[([^\\]\\n]{1,${LINK_LABEL_MAX}})\\]\\(([^)\\s]{1,${LINK_URL_MAX}})\\)`, 'g'), (match, text: string, url: string) => (
      isSafeUrl(url) ? `<a href="${url}" target="_blank" rel="noopener noreferrer">${text}</a>` : match
    ))
    .replace(/\n/g, '<br>')
}

function memoizedRender(source: string, render: (value: string) => string): string {
  const cached = renderCache.get(source)
  if (cached !== undefined) return cached
  const result = render(source)
  if (renderCache.size >= RENDER_CACHE_LIMIT) {
    const oldest = renderCache.keys().next().value
    if (oldest !== undefined) renderCache.delete(oldest)
  }
  renderCache.set(source, result)
  return result
}

export function renderSafeMarkdown(source: string): string {
  return memoizedRender(source, (value) => {
    const blocks = value.split(/\n{2,}/).filter((block) => block.trim().length > 0)
    if (blocks.length === 0) return ''
    return blocks.map((block) => `<p>${renderInline(escapeHtml(block))}</p>`).join('')
  })
}
