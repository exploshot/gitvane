const HTML_ESCAPES: Record<string, string> = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }
const MARKDOWN_PUNCTUATION = new Set(Array.from('!"#$%&\'()*+,-./:;<=>?@[\\]^_`{|}~'))
const SAFE_LINK_PROTOCOLS = ['http://', 'https://']
// see NGG-232 H2: bounded quantifiers cap backtracking on an unmatched opener
const INLINE_SPAN_MAX = 2000
const LINK_LABEL_MAX = 300
const LINK_URL_MAX = 2000
const LIST_ITEM = /^([ \t]*)([-+*]|\d+[.)])([ \t]+)(.*)$/
const LIST_TAB_WIDTH = 4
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

type ListFrame = { indent: number; contentIndent: number; kind: 'ul' | 'ol' }

function listIndent(whitespace: string): number {
  return Array.from(whitespace).reduce((width, character) => width + (character === '\t' ? LIST_TAB_WIDTH : 1), 0)
}

function renderBlocks(value: string): string {
  let rendered = ''
  let paragraph: string[] = []
  const lists: ListFrame[] = []

  function flushParagraph(): void {
    if (paragraph.length === 0) return
    rendered += `<p>${renderInline(escapeHtmlAndMarkdown(paragraph.join('\n')))}</p>`
    paragraph = []
  }

  function closeList(): void {
    const list = lists.pop()
    if (list !== undefined) rendered += `</li></${list.kind}>`
  }

  for (const line of value.split('\n')) {
    if (line.trim().length === 0) {
      flushParagraph()
      continue
    }

    const match = LIST_ITEM.exec(line)
    const whitespace = match?.[1]
    const marker = match?.[2]
    const separator = match?.[3]
    const content = match?.[4]
    if (whitespace !== undefined && marker !== undefined && separator !== undefined && content !== undefined) {
      flushParagraph()
      const indent = listIndent(whitespace)
      const kind = /^\d/.test(marker) ? 'ol' : 'ul'
      while (lists.length > 0) {
        const current = lists[lists.length - 1]
        if (current === undefined || indent >= current.indent) break
        closeList()
      }
      const current = lists[lists.length - 1]
      if (current !== undefined && indent < current.contentIndent && kind !== current.kind) closeList()
      const parent = lists[lists.length - 1]
      if (parent !== undefined && indent < parent.contentIndent) {
        rendered += '</li><li>'
      } else {
        const start = kind === 'ol' ? ` start="${marker.slice(0, -1)}"` : ''
        rendered += kind === 'ol'
          ? `<ol class="list-decimal pl-gc-16"${start}><li>`
          : '<ul class="list-disc pl-gc-16"><li>'
        lists.push({ indent, contentIndent: indent + marker.length + listIndent(separator), kind })
      }
      rendered += renderInline(escapeHtmlAndMarkdown(content))
      continue
    }

    const continuationIndent = listIndent(line.slice(0, line.length - line.trimStart().length))
    while (lists.length > 0) {
      const current = lists[lists.length - 1]
      if (current === undefined || continuationIndent >= current.contentIndent) break
      closeList()
    }
    const current = lists[lists.length - 1]
    if (current !== undefined && continuationIndent >= current.contentIndent) {
      rendered += `<br>${renderInline(escapeHtmlAndMarkdown(line.trimStart()))}`
      continue
    }
    while (lists.length > 0) closeList()
    paragraph.push(line)
  }

  flushParagraph()
  while (lists.length > 0) closeList()
  return rendered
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
  return memoizedRender(source, renderBlocks)
}
