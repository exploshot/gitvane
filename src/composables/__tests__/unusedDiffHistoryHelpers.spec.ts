import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { expect, it } from 'vitest'

const composables = resolve(process.cwd(), 'src/composables')

it('keeps retired diff and history helpers out of production composables', () => {
  expect(existsSync(resolve(composables, 'useSplitDiff.ts'))).toBe(false)
  expect(readFileSync(resolve(composables, 'useIndexedHistory.ts'), 'utf8')).not.toMatch(/\buseIndexedScrollAnchor\b/)
})
