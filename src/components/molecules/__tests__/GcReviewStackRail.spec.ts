import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it } from 'vitest'

import GcReviewStackRail from '@/components/organisms/GcReviewStackRail.vue'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { REVIEW_STACK_FILE_ROW_HEIGHT_PX, REVIEW_STACK_PATH_SEPARATOR, REVIEW_STACK_ROW_HEIGHT_PX } from '@/constants/reviewAnalysis'
import { reviewAnalysis, reviewFile, reviewStack } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewAnalysis, ReviewAnalysisManifest, ReviewFile, ReviewStack } from '@/types/generated/bindings'

function file(id: string): ReviewFile {
  return reviewFile({
    id,
    path: `src/${id}.ts`,
    previousPath: null,
    reviewPriority: 'primary',
    changeKind: 'runtime',
    explanation: `The ${id} change.`,
    lineCoverage: { kind: 'complete' },
    sectionTree: null,
  })
}

function stack(id: string): ReviewStack {
  return reviewStack({ id, title: `Stack ${id}`, explanation: `Review ${id} first.`, fileIds: [id] })
}

function analysis(stackCount: number): ReviewAnalysis {
  const stackIds = Array.from({ length: stackCount }, (_, index) => `stack-${index}`)
  return reviewAnalysis({
    scope: {
      providerKind: 'gitHub',
      providerAccountId: 'account-1',
      providerRepositoryId: 'repository-1',
      pullRequestId: 'pull-request-1',
      baseOid: '1'.repeat(40),
      headOid: '2'.repeat(40),
    },
    intent: 'Confirm the request path.',
    summary: 'Inspect every stack.',
    confidence: null,
    stacks: stackIds.map(stack),
    files: stackIds.map(file),
    fileTree: stackIds.map((id) => ({ stackId: id, tree: { branches: [] } })),
  })
}

const STACK_RAIL_FIXTURE_STACKS = 12

beforeEach(() => setActivePinia(createPinia()))

describe('GcReviewStackRail', () => {
  it('renders the small stack population in the panel flow', () => {
    const fixture = analysis(STACK_RAIL_FIXTURE_STACKS)
    expect(fixture.stacks.length).toBeGreaterThan(1)
    const wrapper = mount(GcReviewStackRail, {
      props: { analysis: fixture, selectedStackId: null },
    })

    const root = wrapper.get('.review-stack-rail')
    expect(root.classes()).toContain('review-stack-rail')

    const rows = wrapper.findAll('[data-review-stack]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(fixture.stacks.length)
  })

  it('leaves all-stack selection to the review route header', () => {
    const wrapper = mount(GcReviewStackRail, {
      props: { analysis: analysis(2), selectedStackId: 'stack-0' },
    })
    const rows = wrapper.findAll('[data-review-stack]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.every(row => row.attributes('data-review-stack') !== 'all')).toBe(true)
  })

  it('reports stack review coverage to background tasks without inline progress bars', () => {
    const fixture = analysis(2)
    const wrapper = mount(GcReviewStackRail, { props: { analysis: fixture, selectedStackId: null } })
    const tasks = useBackgroundTasksStore()
    expect(wrapper.findAll('progress')).toHaveLength(0)
    expect(wrapper.get('[data-review-progress]').text()).toBe('0 of 1 reviewed')
    expect(tasks.tasks.map(task => task.progress)).toEqual([
      { completed: 0, total: 1 }, { completed: 0, total: 1 },
    ])
    useReviewMarksStore().marks.current = [{
      headOid: fixture.scope.headOid,
      nodeId: { kind: 'file', fileId: 'stack-0' },
      contentAnchor: null,
    }]
    expect(tasks.tasks.map(task => task.progress)).toEqual([{ completed: 0, total: 1 }])
    wrapper.unmount()
    expect(tasks.tasks).toHaveLength(0)
  })
})

it('shows only the selected stack explanation and files with navigation', async () => {
  const fixture = analysis(2)
  expect(fixture.files).toHaveLength(2)
  const wrapper = mount(GcReviewStackRail, { props: { analysis: fixture, selectedStackId: 'stack-0' } })
  expect(wrapper.findAll('.review-stack-explanation')).toHaveLength(1)
  expect(wrapper.findAll('[data-review-file]')).toHaveLength(1)
  await wrapper.get('[data-review-file="stack-0"]').trigger('click')
  expect(wrapper.emitted('selectFile')?.[0]).toEqual([fixture.files[0]])
})

it('mutes an unrelated stack', () => {
  const fixture = analysis(1)
  fixture.stacks[0]!.cohesion = { kind: 'unrelated' }
  const wrapper = mount(GcReviewStackRail, { props: { analysis: fixture, selectedStackId: null } })
  expect(wrapper.get('[data-review-stack="stack-0"]').classes()).toContain('review-stack-row--unrelated')
})

it('counts section marks and per-file folds without an extra file mark', () => {
  const fixture = analysis(1)
  const file = fixture.files[0]!
  file.sectionTree = { branches: [], sections: [{ id: 'section', contentAnchor: 'd'.repeat(64), title: 'Section', reviewPriority: 'primary', changeKind: 'runtime', explanation: 'Why', changedLineRanges: [], ranking: file.ranking }] }
  useReviewMarksStore().marks.current = [{ headOid: fixture.scope.headOid, nodeId: { kind: 'section', fileId: file.id, sectionId: 'section' }, contentAnchor: null }]
  const wrapper = mount(GcReviewStackRail, { props: { analysis: fixture, selectedStackId: 'stack-0', foldedSectionIds: ['section:stack-0:section'] } })
  expect(wrapper.get('[data-review-progress]').text()).toBe('1 of 1 reviewed')
  expect(wrapper.get('[data-review-file]').text()).toContain('1 folded')
  expect(wrapper.get('[data-review-file]').attributes('data-reviewed')).toBe('true')
})

it('keeps long file paths in fixed-height rows with the full path in the title', () => {
  const fixture = analysis(1)
  const path = `src/${'long-directory/'.repeat(20)}entry.ts`
  fixture.files[0]!.path = path
  expect(fixture.files).toHaveLength(1)
  const wrapper = mount(GcReviewStackRail, { props: { analysis: fixture, selectedStackId: 'stack-0' } })
  const row = wrapper.get('[data-review-file="stack-0"]')
  expect(row.classes()).toContain('gc-list-row')
  expect(row.attributes('style')).toContain(`height: ${REVIEW_STACK_FILE_ROW_HEIGHT_PX}px`)
  expect(row.attributes('title')).toBe(path)
  expect(row.get('.review-stack-file-basename').text()).toBe('entry.ts')
  expect(row.get('.review-stack-file-directory').text()).toBe(path.slice(0, -'entry.ts'.length - 1))
  expect(row.get('.review-stack-file-separator').text()).toBe(REVIEW_STACK_PATH_SEPARATOR)
  expect(row.get('.review-stack-file-path').text()).toBe(path)
})

it('keeps one visible separator between a truncated directory and basename', () => {
  const fixture = analysis(1)
  const paths = ['/crates/providers/src/github.rs', '/crates/cli/tests/stack.rs']
  fixture.files = paths.map((path, index) => ({ ...file(`file-${index}`), path }))
  fixture.stacks[0]!.fileIds = fixture.files.map(entry => entry.id)
  expect(fixture.files.length).toBeGreaterThan(0)
  const wrapper = mount(GcReviewStackRail, { props: { analysis: fixture, selectedStackId: 'stack-0' } })
  const rows = wrapper.findAll('[data-review-file]')
  expect(rows.length).toBeGreaterThan(0)
  expect(rows).toHaveLength(paths.length)
  rows.forEach((row, index) => {
    const path = paths[index]
    if (path === undefined) throw new Error('Missing file path')
    const separator = path.lastIndexOf(REVIEW_STACK_PATH_SEPARATOR)
    expect(row.get('.review-stack-file-directory').text()).toBe(path.slice(0, separator))
    expect(row.findAll('.review-stack-file-separator')).toHaveLength(1)
    expect(row.get('.review-stack-file-separator').text()).toBe(REVIEW_STACK_PATH_SEPARATOR)
    expect(row.get('.review-stack-file-path').text()).toBe(path)
  })
})

it('preserves the basename before shrinking a long directory prefix', () => {
  const fixture = analysis(1)
  const basename = 'provider_adapter.rs'
  fixture.files[0]!.path = `${'deep-directory/'.repeat(12)}${basename}`
  const wrapper = mount(GcReviewStackRail, { props: { analysis: fixture, selectedStackId: 'stack-0' } })
  const rows = wrapper.findAll('[data-review-file]')
  expect(rows.length).toBeGreaterThan(0)
  expect(rows[0]!.get('.review-stack-file-basename').text()).toBe(basename)
  expect(rows[0]!.get('.review-stack-file-directory').text().length).toBeGreaterThan(basename.length)
})

it('lists every file in a ten-file stack with path space ahead of metadata', () => {
  const fixture = analysis(1)
  const paths = Array.from({ length: 10 }, (_, index) => `crates/provider/deep/file-${index}.rs`)
  fixture.files = paths.map((path, index) => ({ ...file(`file-${index}`), path }))
  fixture.stacks[0]!.fileIds = fixture.files.map(file => file.id)
  expect(fixture.stacks[0]!.fileIds.length).toBeGreaterThan(0)
  const wrapper = mount(GcReviewStackRail, { props: { analysis: fixture, selectedStackId: 'stack-0' } })
  const rows = wrapper.findAll('[data-review-file]')
  expect(rows.length).toBeGreaterThan(0)
  expect(rows).toHaveLength(paths.length)
  expect(rows.map(row => row.get('.review-stack-file-basename').text())).toEqual(paths.map(path => path.split('/').at(-1)))
  expect(rows.every(row => row.find('.review-stack-file-meta').exists())).toBe(true)
})

it('keeps long stack copy in fixed-height rows with full text in tooltips', () => {
  const fixture = analysis(1)
  const title = 'Long stack title '.repeat(20)
  const explanation = 'Long explanation '.repeat(20)
  fixture.stacks[0]!.title = title
  fixture.stacks[0]!.explanation = explanation
  const wrapper = mount(GcReviewStackRail, { props: { analysis: fixture, selectedStackId: 'stack-0' } })
  const row = wrapper.get('[data-review-stack="stack-0"]')
  expect(row.attributes('style')).toContain(`height: ${REVIEW_STACK_ROW_HEIGHT_PX}px`)
  expect(row.attributes('title')).toContain(title)
  expect(row.attributes('title')).toContain(explanation)
  expect(row.get('.review-stack-title').attributes('title')).toBeUndefined()
  expect(row.get('.review-stack-explanation').attributes('title')).toBeUndefined()
  expect(row.findAll('[data-count-badge]')).toHaveLength(2)
  expect(row.get('[data-count-badge]').attributes('title')).toBe(row.get('[data-count-badge]').text())
  expect(row.get('[data-review-progress]').attributes('title')).toBe(row.get('[data-review-progress]').text())
})

it('shows named pending stacks before their chunks arrive and renders each published stack', async () => {
  const full = analysis(2)
  const partial = {
    ...full,
    stacks: full.stacks.slice(0, 1),
    files: full.files.slice(0, 1),
    fileTree: full.fileTree.slice(0, 1),
  }
  const manifest: ReviewAnalysisManifest = {
    schemaVersion: full.schemaVersion,
    generation: 'generation',
    scope: full.scope,
    intent: full.intent,
    summary: full.summary,
    confidence: full.confidence,
    orderRuleVersion: full.orderRuleVersion,
    orderRuleDigest: full.orderRuleDigest,
    relationsTruncated: full.relationsTruncated,
    stackIds: full.stacks.map(stack => stack.id),
    stackSummaries: full.stacks.map(stack => ({ id: stack.id, title: stack.title, fileCount: stack.fileIds.length })),
    fileIds: full.files.map(file => file.id),
    fileTreeStackIds: full.fileTree.map(tree => tree.stackId),
    pendingStackIds: [full.stacks[1]!.id],
    complete: false,
  }
  const wrapper = mount(GcReviewStackRail, { props: { analysis: partial, manifest, selectedStackId: null } })
  const pending = wrapper.get('[data-review-stack="stack-1"]')
  expect(pending.text()).toContain(full.stacks[1]!.title)
  expect(pending.find('.review-stack-counts').exists()).toBe(false)
  expect(pending.attributes('aria-busy')).toBe('true')
  expect(pending.attributes('disabled')).toBeDefined()
  await wrapper.setProps({ analysis: full, manifest: { ...manifest, pendingStackIds: [], complete: true } })
  const published = wrapper.get('[data-review-stack="stack-1"]')
  expect(published.attributes('disabled')).toBeUndefined()
  expect(published.text()).toContain(full.stacks[1]!.title)
})

it('omits inline page loading progress for a stack whose chunk is being fetched', () => {
  const full = analysis(2)
  const partial = { ...full, stacks: full.stacks.slice(0, 1), files: full.files.slice(0, 1), fileTree: full.fileTree.slice(0, 1) }
  const manifest: ReviewAnalysisManifest = {
    schemaVersion: full.schemaVersion,
    generation: 'generation',
    scope: full.scope,
    intent: full.intent,
    summary: full.summary,
    confidence: full.confidence,
    orderRuleVersion: full.orderRuleVersion,
    orderRuleDigest: full.orderRuleDigest,
    relationsTruncated: full.relationsTruncated,
    stackIds: full.stacks.map(stack => stack.id),
    stackSummaries: full.stacks.map(stack => ({ id: stack.id, title: stack.title, fileCount: stack.fileIds.length })),
    fileIds: full.files.map(file => file.id),
    fileTreeStackIds: full.fileTree.map(tree => tree.stackId),
    pendingStackIds: [],
    complete: false,
  }
  const wrapper = mount(GcReviewStackRail, { props: { analysis: partial, manifest, pageLoading: { 1: true }, selectedStackId: null } })

  const pending = wrapper.get('[data-review-stack="stack-1"]')
  expect(pending.attributes('aria-busy')).toBe('true')
  expect(pending.find('progress').exists()).toBe(false)
  expect(pending.find('.review-stack-counts').exists()).toBe(false)
})
