const HTML_ESCAPES: Record<string, string> = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }
const MARKDOWN_PUNCTUATION = new Set(Array.from('!"#$%&\'()*+,-./:;<=>?@[\\]^_`{|}~'))
const SAFE_LINK_PROTOCOLS = ['http://', 'https://']
// see NGG-232 H2: bounded quantifiers cap backtracking on an unmatched opener
const INLINE_SPAN_MAX = 2000
const LINK_LABEL_MAX = 300
const LINK_URL_MAX = 2000
export const SAFE_MARKDOWN_MAX_SOURCE_BYTES = 64 * 1024
const RENDER_CACHE_BYTE_BUDGET = 2 * 1024 * 1024

const encoder = new TextEncoder()
const renderCache = new Map<string, { rendered: string; bytes: number }>()
let renderCacheBytes = 0

function escapeHtml(value: string): string {
  return value.replace(/[&<>"']/g, (char) => HTML_ESCAPES[char] ?? char)
}

function escapeHtmlAndMarkdown(value: string): string {
  let rendered = ''
  for (let index = 0; index < value.length; index += 1) {
    const character = value[index]
    const escaped = value[index + 1]
    if (character === '\\' && escaped !== undefined && MARKDOWN_PUNCTUATION.has(escaped)) {
      rendered += `&#${escaped.charCodeAt(0)};`
      index += 1
    } else if (character !== undefined) rendered += HTML_ESCAPES[character] ?? character
  }
  return rendered
}

function isSafeUrl(url: string): boolean {
  return SAFE_LINK_PROTOCOLS.some((protocol) => url.startsWith(protocol))
}

function renderInline(escaped: string): string {
  return escaped
    .replace(new RegExp(`\`([^\`\\n]{1,${INLINE_SPAN_MAX}})\``, 'g'), (_match, code: string) => (
      `<code>${code.replace(/[*\[\]()]/g, character => `&#${character.charCodeAt(0)};`)}</code>`
    ))
    .replace(new RegExp(`\\*\\*([^*\\n]{1,${INLINE_SPAN_MAX}})\\*\\*`, 'g'), '<strong>$1</strong>')
    .replace(new RegExp(`(?<!\\*)\\*([^*\\n]{1,${INLINE_SPAN_MAX}})\\*(?!\\*)`, 'g'), '<em>$1</em>')
    .replace(new RegExp(`\\[([^\\]\\n]{1,${LINK_LABEL_MAX}})\\]\\(([^)\\s]{1,${LINK_URL_MAX}})\\)`, 'g'), (match, text: string, url: string) => (
      isSafeUrl(url) ? `<a href="${url}" target="_blank" rel="noopener noreferrer">${text}</a>` : match
    ))
    .replace(/\n/g, '<br>')
}

function memoizedRender(source: string, render: (value: string) => string): string {
  const cached = renderCache.get(source)
  if (cached !== undefined) return cached.rendered
  const result = render(source)
  const entryBytes = encoder.encode(source).length + encoder.encode(result).length
  if (entryBytes > RENDER_CACHE_BYTE_BUDGET) return result
  while (renderCacheBytes + entryBytes > RENDER_CACHE_BYTE_BUDGET) {
    const oldest = renderCache.keys().next().value
    if (oldest === undefined) break
    const evicted = renderCache.get(oldest)
    if (evicted === undefined) break
    renderCache.delete(oldest)
    renderCacheBytes -= evicted.bytes
  }
  renderCache.set(source, { rendered: result, bytes: entryBytes })
  renderCacheBytes += entryBytes
  return result
}

export function renderSafeMarkdown(source: string): string {
  if (source.length > SAFE_MARKDOWN_MAX_SOURCE_BYTES || encoder.encode(source).length > SAFE_MARKDOWN_MAX_SOURCE_BYTES) {
    return memoizedRender(source, (value) => value.trim().length === 0 ? '' : `<p>${escapeHtml(value).replace(/\n/g, '<br>')}</p>`)
  }
  return memoizedRender(source, (value) => {
    const blocks = value.split(/\n{2,}/).filter((block) => block.trim().length > 0)
    if (blocks.length === 0) return ''
    return blocks.map((block) => `<p>${renderInline(escapeHtmlAndMarkdown(block))}</p>`).join('')
  })
}
