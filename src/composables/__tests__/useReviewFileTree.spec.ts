import { describe, expect, it } from 'vitest'

import { buildReviewFileTreeRows } from '@/composables/useReviewFileTree'

const PATHS = [
  'src/components/organisms/GcPrDiffViewer.vue',
  'src/components/organisms/GcProviderReview.vue',
  'src/components/molecules/GcReviewStackRail.vue',
  'src/constants/reviewFileTree.ts',
  'README.md',
]

describe('buildReviewFileTreeRows', () => {
  it('nests every path under directory nodes carrying their change counts', () => {
    const directories = new Set(PATHS.filter(path => path.includes('/')).map(path => path.slice(0, path.lastIndexOf('/'))))
    expect(directories.size).toBeGreaterThan(0)
    expect(PATHS.length).toBeGreaterThan(directories.size)

    const rows = buildReviewFileTreeRows(PATHS, new Set())
    const files = rows.filter(row => row.kind === 'file')
    expect(files).toHaveLength(PATHS.length)
    expect(new Set(files.map(row => row.fileIndex)).size).toBe(PATHS.length)
    expect(files.every(row => row.name === PATHS[row.fileIndex ?? -1]?.split('/').at(-1))).toBe(true)

    const root = rows.find(row => row.kind === 'directory')
    expect(root?.id).toBe('src')
    expect(root?.depth).toBe(0)
    expect(root?.fileCount).toBe(PATHS.filter(path => path.startsWith('src/')).length)
  })

  it('collapses a single-child directory chain into one legible node', () => {
    const rows = buildReviewFileTreeRows(['a/b/c/one.ts'], new Set())
    const directories = rows.filter(row => row.kind === 'directory')
    expect(directories).toHaveLength(1)
    expect(directories[0]?.id).toBe('a/b/c')
    expect(directories[0]?.name).toBe('a/b/c')
  })

  it('hides the descendants of a collapsed directory without losing its count', () => {
    const expanded = buildReviewFileTreeRows(PATHS, new Set())
    const collapsed = buildReviewFileTreeRows(PATHS, new Set(['src']))
    const hidden = PATHS.filter(path => path.startsWith('src/'))
    expect(hidden.length).toBeGreaterThan(0)
    expect(expanded.some(row => row.id.startsWith('src/'))).toBe(true)
    expect(collapsed.some(row => row.id.startsWith('src/'))).toBe(false)
    expect(collapsed.filter(row => row.kind === 'file').map(row => row.id)).toEqual(PATHS.filter(path => !path.startsWith('src/')))
    expect(collapsed.find(row => row.id === 'src')?.fileCount).toBe(hidden.length)
  })
})
