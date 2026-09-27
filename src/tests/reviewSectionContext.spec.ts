import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcReviewSectionContext from '@/components/molecules/GcReviewSectionContext.vue'
import { reviewAnalysis, reviewFile, reviewStack } from '@/tests/support/reviewAnalysisFixtures'

function fixture() {
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'account', providerRepositoryId: 'repo', pullRequestId: 'pr', baseOid: 'a', headOid: 'b' },
    intent: 'Intent', summary: 'Summary', confidence: null,
    stacks: [reviewStack({ id: 'stack', title: 'Stack', explanation: 'Stack explanation', fileIds: ['file'] })],
    files: [reviewFile({
      id: 'file', path: 'src/file.ts', previousPath: null, reviewPriority: 'primary', changeKind: 'runtime', explanation: 'File explanation', lineCoverage: { kind: 'complete' },
      sectionTree: {
        sections: ['root', 'child'].map(id => ({ id, title: id, explanation: `Why ${id}`, reviewPriority: 'primary', changeKind: 'runtime', changedLineRanges: [] })),
        branches: [{ parentId: 'root', childId: 'child', order: 0, explanation: 'Calls child' }],
      },
    })],
    fileTree: [{ stackId: 'stack', tree: { branches: [] } }],
  })
}

describe('review section context', () => {
  it('shows section evidence and navigates to its parent', async () => {
    const analysis = fixture()
    expect(analysis.files[0]?.sectionTree?.sections).toHaveLength(2)
    const wrapper = mount(GcReviewSectionContext, { props: { analysis, nodeId: { kind: 'section', fileId: 'file', sectionId: 'child' } } })
    expect(wrapper.text()).toContain('Why child')
    expect(wrapper.text()).toContain('Calls child')
    expect(wrapper.text()).toContain('Ranking')
    await wrapper.get('button').trigger('click')
    expect(wrapper.emitted('selectNode')).toEqual([[{ kind: 'section', fileId: 'file', sectionId: 'root' }]])
  })

  it('shows leads-to branches and omits unavailable ranking signals', () => {
    const analysis = fixture()
    const wrapper = mount(GcReviewSectionContext, { props: { analysis, nodeId: { kind: 'section', fileId: 'file', sectionId: 'root' } } })
    expect(wrapper.text()).toContain('Entry point')
    expect(wrapper.text()).toContain('Leads to')
    expect(wrapper.text()).toContain('Calls child')
    expect(wrapper.findAll('li')).toHaveLength(0)
  })
})

it('bridges file-tree edges through entry sections', async () => {
  const analysis = fixture()
  const source = analysis.files[0]!
  analysis.files.push({ ...source, id: 'other', path: 'src/other.ts', sectionTree: { sections: [{ ...source.sectionTree!.sections[0]!, id: 'other-root', title: 'Other entry' }], branches: [] } })
  analysis.stacks[0]!.fileIds.push('other')
  analysis.fileTree[0]!.tree.branches.push({ parentId: 'file', childId: 'other', order: 0, explanation: 'Cross-file dependency' })
  expect(analysis.files).toHaveLength(2)
  const wrapper = mount(GcReviewSectionContext, { props: { analysis, nodeId: { kind: 'section', fileId: 'other', sectionId: 'other-root' } } })
  expect(wrapper.text()).toContain('Cross-file dependency')
  await wrapper.get('button').trigger('click')
  expect(wrapper.emitted('selectNode')).toEqual([[{ kind: 'section', fileId: 'file', sectionId: 'root' }]])
})

it('keeps independent section roots independent in detail navigation', () => {
  const analysis = fixture()
  const tree = analysis.files[0]!.sectionTree!
  tree.branches = []
  expect(tree.sections).toHaveLength(2)
  const wrapper = mount(GcReviewSectionContext, { props: { analysis, nodeId: { kind: 'section', fileId: 'file', sectionId: 'child' } } })
  expect(wrapper.text()).toContain('Entry point')
  expect(wrapper.findAll('button')).toHaveLength(0)
})

it('exposes file relations on entry sections across stacks', async () => {
  const analysis = fixture()
  const source = analysis.files[0]!
  analysis.files.push({ ...source, id: 'other', path: 'src/other.ts', sectionTree: { sections: [{ ...source.sectionTree!.sections[0]!, id: 'other-root', title: 'Other entry' }], branches: [] } })
  analysis.stacks.push(reviewStack({ id: 'other-stack', title: 'Other stack', explanation: 'Other stack explanation', fileIds: ['other'] }))
  analysis.fileTree.push({ stackId: 'other-stack', tree: { branches: [] } })
  analysis.relations.push({ fromNodeId: { kind: 'file', fileId: 'file' }, toNodeId: { kind: 'file', fileId: 'other' }, kind: 'moduleImport', weight: 8, evidence: { kind: 'importSpecifier', specifier: './other' } })
  expect(analysis.stacks).toHaveLength(2)
  expect(analysis.relations).toHaveLength(1)
  const wrapper = mount(GcReviewSectionContext, { props: { analysis, nodeId: { kind: 'section', fileId: 'other', sectionId: 'other-root' } } })
  expect(wrapper.text()).toContain('Relations')
  expect(wrapper.text()).toContain('Module import')
  await wrapper.get('button').trigger('click')
  expect(wrapper.emitted('selectNode')).toEqual([[{ kind: 'section', fileId: 'file', sectionId: 'root' }]])
})
