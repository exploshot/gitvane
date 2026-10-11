import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import { parse } from '@vue/compiler-sfc'

const COMPONENTS = resolve('src/components')

function tags(source: string): string[] {
  const { descriptor } = parse(source)
  const result: string[] = []
  const stack: unknown[] = [descriptor.template?.ast]
  while (stack.length) {
    const node = stack.pop()
    if (node && typeof node === 'object' && 'tag' in node && typeof node.tag === 'string') result.push(node.tag)
    if (node && typeof node === 'object' && 'children' in node && Array.isArray(node.children)) stack.push(...node.children)
  }
  return result
}

describe('canvas foundation', () => {
  it('mounts the same canvas host and controls in review and flow canvases', () => {
    const paths = ['GcReviewConstellation.vue', 'GcNodeCanvas.vue']
    expect(paths.length).toBe(2)
    for (const name of paths) {
      const source = readFileSync(resolve(COMPONENTS, 'organisms', name), 'utf8')
      expect(tags(source)).toContain('GcCanvasHost')
      expect(tags(source)).toContain('GcCanvasControls')
    }
  })
})
