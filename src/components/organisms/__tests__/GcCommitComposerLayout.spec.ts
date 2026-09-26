import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

const composerPath = fileURLToPath(new URL('../GcCommitComposer.vue', import.meta.url))
const viewPath = fileURLToPath(new URL('../../views/GcRepositoryView.vue', import.meta.url))

function scopedStyle(path: string): string {
  const source = readFileSync(path, 'utf8')
  const style = source.match(/<style scoped>([\s\S]*?)<\/style>/)
  expect(style).not.toBeNull()
  return style![1]!
}

describe('commit panel layout', () => {
  it('keeps the submit button in the scrollable form flow', () => {
    const style = document.createElement('style')
    style.textContent = `${scopedStyle(composerPath)}\n${scopedStyle(viewPath)}`
    document.head.append(style)

    const panel = document.createElement('div')
    panel.className = 'inspector-composer'
    panel.innerHTML = '<form class="commit-composer"><textarea></textarea><button class="command-submit">Commit</button></form>'
    document.body.append(panel)

    try {
      expect(getComputedStyle(panel).overflowY).toBe('auto')
      expect(getComputedStyle(panel).maxHeight).toBe('45%')
      expect(getComputedStyle(panel.querySelector('button')!).position).not.toMatch(/^(sticky|fixed|absolute)$/)
    } finally {
      panel.remove()
      style.remove()
    }
  })
})
