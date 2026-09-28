import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcDiffComparisonLabels from '@/components/molecules/GcDiffComparisonLabels.vue'
import { DIFF_COMPARISON_COPY } from '@/constants/diffComparison'
import { DETAIL_SHA_LENGTH } from '@/constants/repositoryView'
import type { DiffTarget } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)

const oldSha = 'a'.repeat(40)
const newSha = 'b'.repeat(40)
const comparisons: { target: DiffTarget; before: string; after: string }[] = [
  { target: { kind: 'workdirToIndex' }, before: DIFF_COMPARISON_COPY.index, after: DIFF_COMPARISON_COPY.workingTree },
  { target: { kind: 'indexToHead' }, before: DIFF_COMPARISON_COPY.head, after: DIFF_COMPARISON_COPY.index },
  { target: { kind: 'treeToTree', oldSha, newSha }, before: oldSha, after: newSha },
  { target: { kind: 'emptyTreeToTree', newSha }, before: DIFF_COMPARISON_COPY.emptyTree, after: newSha },
  { target: { kind: 'treeToWorkdir', sha: oldSha }, before: oldSha, after: DIFF_COMPARISON_COPY.workingTree },
]

describe('GcDiffComparisonLabels', () => {
  it.each(comparisons)('labels the actual sides of $target.kind', ({ target, before, after }) => {
    const wrapper = mount(GcDiffComparisonLabels, { props: { target } })
    const sides = wrapper.findAll('[data-diff-side]')
    expect(sides).toHaveLength(2)
    for (const [side, identity] of [['before', before], ['after', after]] as const) {
      const column = wrapper.get(`[data-diff-side="${side}"]`)
      expect(column.text()).toContain(DIFF_COMPARISON_COPY[side])
      const revision = column.get('code')
      expect(revision.attributes('title')).toBe(identity)
      expect(revision.attributes('aria-label')).toBe(identity)
      expect(revision.text()).toBe(identity === oldSha || identity === newSha ? identity.slice(0, DETAIL_SHA_LENGTH) : identity)
    }
  })

  it('does not invent a revision when the comparison is unavailable', () => {
    const wrapper = mount(GcDiffComparisonLabels, { props: { target: null } })
    expect(wrapper.findAll('[data-diff-side]')).toHaveLength(2)
    expect(wrapper.text()).toContain(DIFF_COMPARISON_COPY.before)
    expect(wrapper.text()).toContain(DIFF_COMPARISON_COPY.after)
    expect(wrapper.find('code').exists()).toBe(false)
  })

  it('updates both identities when switching from a root commit to a parent comparison', async () => {
    const wrapper = mount(GcDiffComparisonLabels, { props: { target: { kind: 'emptyTreeToTree', newSha } } })
    expect(wrapper.get('[data-diff-side="before"] code').text()).toBe(DIFF_COMPARISON_COPY.emptyTree)
    await wrapper.setProps({ target: { kind: 'treeToTree', oldSha, newSha: oldSha } })
    expect(wrapper.get('[data-diff-side="before"] code').attributes('title')).toBe(oldSha)
    expect(wrapper.get('[data-diff-side="after"] code').attributes('title')).toBe(oldSha)
  })
})
