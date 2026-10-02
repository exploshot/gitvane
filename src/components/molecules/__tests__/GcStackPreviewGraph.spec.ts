import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcStackPreviewGraph from '@/components/molecules/GcStackPreviewGraph.vue'
import { stackPreviewGraphEdgesFor } from '@/composables/useStackPreviewGraph'
import type { StackPreviewGraphSide } from '@/composables/useStackPreviewGraph'
import { STACK_COPY, STACK_NODE_VERDICT_LABELS } from '@/constants/stacks'
import { diamondPreviewAllVerdicts } from '@/tests/support/stackFixtures'
import type { StackPreview } from '@/types/generated/bindings'

function graph(side: StackPreviewGraphSide, preview: StackPreview = diamondPreviewAllVerdicts()) {
  return mount(GcStackPreviewGraph, { props: { preview, side } })
}

function edgeKey(element: { attributes(name: string): string | undefined }): string {
  return `${element.attributes('data-stack-graph-edge-child')}|${element.attributes('data-stack-graph-edge-parent')}`
}

describe('GcStackPreviewGraph', () => {
  it('draws one mark per branch and one line per preview edge', () => {
    const preview = diamondPreviewAllVerdicts()
    const edges = stackPreviewGraphEdgesFor(preview, 'after')
    const branches = new Set([
      ...edges.flatMap((edge) => [edge.childBranch, edge.parentBranch]),
      ...preview.nodes.map((node) => node.branchName),
    ])
    expect(edges.length).toBeGreaterThan(1)
    expect(branches.size).toBeGreaterThan(1)

    const wrapper = graph('after', preview)
    expect(wrapper.findAll('[data-stack-graph-node]')).toHaveLength(branches.size)
    expect(wrapper.findAll('[data-stack-graph-edge-child]')).toHaveLength(edges.length)
    expect(wrapper.find('[data-stack-graph="after"]').exists()).toBe(true)
  })

  it('marks every graph element with the side it belongs to', () => {
    const wrapper = graph('before')
    const marked = wrapper.findAll('[data-stack-graph-side]')
    expect(marked.length).toBeGreaterThan(1)
    marked.forEach((element) => { expect(element.attributes('data-stack-graph-side')).toBe('before') })
  })

  it('carries the same verdict the preview node rows render', () => {
    const preview = diamondPreviewAllVerdicts()
    expect(preview.nodes.length).toBeGreaterThan(1)
    const wrapper = graph('after', preview)

    preview.nodes.forEach((node) => {
      const mark = wrapper.get(`[data-stack-graph-node="${node.branchName}"]`)
      expect(mark.attributes('data-stack-graph-verdict')).toBe(node.verdict)
      expect(mark.get('title').text()).toContain(STACK_NODE_VERDICT_LABELS[node.verdict])
    })
  })

  it('draws an unresolved child rather than omitting it', () => {
    const preview = diamondPreviewAllVerdicts()
    const unresolved = stackPreviewGraphEdgesFor(preview, 'after')
      .filter((edge) => edge.childOid === null)
      .map((edge) => edge.childBranch)
    expect(unresolved.length).toBeGreaterThan(0)

    const after = graph('after', preview)
    const before = graph('before', preview)
    unresolved.forEach((branchName) => {
      const mark = after.get(`[data-stack-graph-node="${branchName}"]`)
      expect(mark.attributes('data-stack-graph-unresolved')).toBe('true')
      expect(mark.get('title').text()).toBe(
        STACK_COPY.previewGraphUnresolvedNode(branchName, STACK_NODE_VERDICT_LABELS[verdictOf(preview, branchName)]),
      )
      expect(before.get(`[data-stack-graph-node="${branchName}"]`).attributes('data-stack-graph-unresolved')).toBe('false')
    })
    const resolved = after.findAll('[data-stack-graph-unresolved="false"]')
    expect(resolved.length).toBeGreaterThan(0)
  })

  it('distinguishes a join edge from the primary parent edge', () => {
    const preview = diamondPreviewAllVerdicts()
    const joins = stackPreviewGraphEdgesFor(preview, 'after').filter((edge) => !edge.primary)
    expect(joins.length).toBeGreaterThan(0)

    const wrapper = graph('after', preview)
    const drawnJoins = wrapper.findAll('[data-stack-graph-edge-kind="join"]')
    const drawnParents = wrapper.findAll('[data-stack-graph-edge-kind="parent"]')
    expect(drawnJoins).toHaveLength(joins.length)
    expect(drawnParents.length).toBeGreaterThan(0)

    joins.forEach((join) => {
      const drawn = drawnJoins.find((element) =>
        element.attributes('data-stack-graph-edge-child') === join.childBranch &&
        element.attributes('data-stack-graph-edge-parent') === join.parentBranch)
      expect(drawn).toBeDefined()
      expect(drawn?.get('title').text()).toBe(STACK_COPY.previewGraphJoinEdge(join.childBranch, join.parentBranch))
      expect(drawn?.attributes('d')).toBeTruthy()
    })
    const joinKeys = drawnJoins.map(edgeKey)
    const parentKeys = drawnParents.map(edgeKey)
    expect(joinKeys.length + parentKeys.length).toBe(stackPreviewGraphEdgesFor(preview, 'after').length)
    parentKeys.forEach((key) => { expect(joinKeys).not.toContain(key) })
  })

  it('renders an empty canvas without edges when the preview carries none', () => {
    const preview = diamondPreviewAllVerdicts()
    const bare: StackPreview = { ...preview, nodes: [], beforeEdges: [], afterEdges: [] }
    const wrapper = graph('after', bare)
    expect(wrapper.findAll('[data-stack-graph-edge-child]')).toHaveLength(0)
    expect(wrapper.findAll('[data-stack-graph-node]')).toHaveLength(0)
    expect(wrapper.find('[data-stack-graph-canvas="after"]').exists()).toBe(true)
  })
})

function verdictOf(preview: StackPreview, branchName: string) {
  const node = preview.nodes.find((candidate) => candidate.branchName === branchName)
  expect(node).toBeDefined()
  if (node === undefined) throw new Error(branchName)
  return node.verdict
}

it('NGG-910 keeps both diagrams at intrinsic size with a narrow-container cap', () => {
  const preview = diamondPreviewAllVerdicts()
  expect(preview.nodes.length).toBeGreaterThan(0)
  for (const side of ['before', 'after'] as const) {
    const canvas = graph(side, preview).get('svg')
    const dimensions = canvas.attributes('viewBox')?.split(' ')
    expect(dimensions).toHaveLength(4)
    expect(canvas.attributes('width')).toBe(dimensions?.[2])
    expect(canvas.attributes('height')).toBe(dimensions?.[3])
    expect(canvas.classes()).toContain('max-w-full')
    expect(canvas.classes()).not.toContain('w-full')
  }
})
