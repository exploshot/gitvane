import { describe, expect, it } from 'vitest'

import { buildReviewFileTreeRows, reviewFileTreeRowId } from '@/composables/useReviewFileTree'

const PATHS = [
  'src/components/organisms/GcPrDiffViewer.vue',
  'src/components/organisms/GcProviderReview.vue',
  'src/components/molecules/GcReviewStackRail.vue',
  'src/constants/reviewFileTree.ts',
  'README.md',
]

const COLLIDING_PATH = 'docs/api'
const COLLIDING_PATHS = [COLLIDING_PATH, `${COLLIDING_PATH}/index.md`]
const REVIEW_TREE_DEPTH_BOUND = 8_192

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
    expect(files.every(row => row.path === PATHS[row.fileIndex ?? -1])).toBe(true)

    const root = rows.find(row => row.kind === 'directory')
    expect(root?.path).toBe('src')
    expect(root?.depth).toBe(0)
    expect(root?.fileCount).toBe(PATHS.filter(path => path.startsWith('src/')).length)
  })

  it('collapses a single-child directory chain into one legible node', () => {
    const rows = buildReviewFileTreeRows(['a/b/c/one.ts'], new Set())
    const directories = rows.filter(row => row.kind === 'directory')
    expect(directories).toHaveLength(1)
    expect(directories[0]?.path).toBe('a/b/c')
    expect(directories[0]?.name).toBe('a/b/c')
  })

  it('hides the descendants of a collapsed directory without losing its count', () => {
    const rootId = reviewFileTreeRowId('directory', 'src')
    const expanded = buildReviewFileTreeRows(PATHS, new Set())
    const collapsed = buildReviewFileTreeRows(PATHS, new Set([rootId]))
    const hidden = PATHS.filter(path => path.startsWith('src/'))
    expect(hidden.length).toBeGreaterThan(0)
    expect(expanded.some(row => row.path.startsWith('src/'))).toBe(true)
    expect(collapsed.some(row => row.path.startsWith('src/'))).toBe(false)
    expect(collapsed.filter(row => row.kind === 'file').map(row => row.path)).toEqual(PATHS.filter(path => !path.startsWith('src/')))
    expect(collapsed.find(row => row.id === rootId)?.fileCount).toBe(hidden.length)
    expect(expanded.find(row => row.id === rootId)?.fileCount).toBe(hidden.length)
  })

  it('gives a directory row and a file row of the same path distinct stable ids', () => {
    const rows = buildReviewFileTreeRows(COLLIDING_PATHS, new Set())
    expect(rows.length).toBeGreaterThan(COLLIDING_PATHS.length)
    expect(new Set(rows.map(row => row.id)).size).toBe(rows.length)

    const directory = rows.find(row => row.kind === 'directory' && row.path === COLLIDING_PATH)
    const file = rows.find(row => row.kind === 'file' && row.path === COLLIDING_PATH)
    expect(directory).toBeDefined()
    expect(file).toBeDefined()
    expect(directory?.id).not.toBe(file?.id)

    const collapsed = buildReviewFileTreeRows(COLLIDING_PATHS, new Set([directory?.id ?? '']))
    expect(collapsed.filter(row => row.kind === 'file').map(row => row.path)).toEqual([COLLIDING_PATH])
    expect(collapsed.find(row => row.kind === 'directory' && row.path === COLLIDING_PATH)?.id).toBe(directory?.id)
    expect(collapsed.find(row => row.kind === 'file' && row.path === COLLIDING_PATH)?.id).toBe(file?.id)
  })

  it('builds rows for a path deeper than the call stack can traverse', () => {
    const segments: string[] = []
    const paths: string[] = []
    for (let depth = 0; depth < REVIEW_TREE_DEPTH_BOUND; depth += 1) {
      segments.push('a')
      paths.push(`${segments.join('/')}/leaf-${depth}.ts`)
    }

    const rows = buildReviewFileTreeRows(paths, new Set())
    const files = rows.filter(row => row.kind === 'file')
    const directories = rows.filter(row => row.kind === 'directory')
    expect(files.length).toBeGreaterThan(1)
    expect(files).toHaveLength(REVIEW_TREE_DEPTH_BOUND)
    expect(directories.length).toBeGreaterThan(1)
    expect(directories).toHaveLength(REVIEW_TREE_DEPTH_BOUND)
    expect(directories.at(-1)?.depth).toBe(REVIEW_TREE_DEPTH_BOUND - 1)
  }, 30_000)
})
