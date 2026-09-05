import { mount, type VueWrapper } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcCommitGraphHeader from '@/components/molecules/GcCommitGraphHeader.vue'
import GcCommitGraphRow from '@/components/molecules/GcCommitGraphRow.vue'
import GcUncommittedRow from '@/components/molecules/GcUncommittedRow.vue'
import { GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { COMMIT_GRAPH_SHORT_SHA_LENGTH } from '@/constants/graph'
import { childCommit, FIXTURE_NOW_MS, makeBranch } from './repositoryFixtures'

const CHANGE_COUNT = 3
const ELAPSED_HOURS = 1

function mountRow(refs = [] as ReturnType<typeof makeBranch>[], selected = false) {
  return mount(GcCommitGraphRow, {
    props: { commit: childCommit, refs, selected, now: FIXTURE_NOW_MS },
  })
}

describe('GcCommitGraphHeader', () => {
  it('names the six aligned repository columns in order', () => {
    const wrapper = mount(GcCommitGraphHeader)
    const columns = wrapper.findAll('span')
    expect(columns.length).toBeGreaterThan(0)
    expect(columns.map((column) => column.text())).toEqual([
      GRAPH_WORKSPACE_COPY.refs,
      GRAPH_WORKSPACE_COPY.graph,
      GRAPH_WORKSPACE_COPY.message,
      REPOSITORY_COPY.columnAuthor,
      REPOSITORY_COPY.columnWhen,
      REPOSITORY_COPY.columnSha,
    ])
  })
})

describe('GcCommitGraphRow', () => {
  it('renders the summary, author, relative time and short sha', () => {
    const wrapper = mountRow()
    expect(wrapper.attributes('data-selected')).toBe('false')
    expect(wrapper.text()).toContain(childCommit.summary)
    expect(wrapper.text()).toContain(childCommit.author.name)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.elapsed(ELAPSED_HOURS, 'h'))
    const shortSha = childCommit.sha.slice(0, COMMIT_GRAPH_SHORT_SHA_LENGTH)
    expect(shortSha).toHaveLength(COMMIT_GRAPH_SHORT_SHA_LENGTH)
    expect(wrapper.get('span.font-mono').text()).toBe(shortSha)
  })

  it('keeps refs in a dedicated single-line column with accessible overflow names', () => {
    const names = ['main', 'origin/main']
    const refs = [makeBranch(names[0]!, childCommit.sha), makeBranch(names[1]!, childCommit.sha, 'remoteBranch')]
    const wrapper = mountRow(refs)
    const chips = wrapper.findAllComponents(GcRefChip)
    expect(chips.length).toBeGreaterThan(0)
    expect(chips).toHaveLength(1)
    expect(chips.map((chip: VueWrapper<InstanceType<typeof GcRefChip>>) => [chip.props('label'), chip.props('tone')]))
      .toEqual([[names[0], 'untracked']])
    expect(wrapper.get('[data-ref-column]').attributes('title')).toContain(names[1])
    expect(wrapper.get('[data-ref-column]').text()).toContain('+1')
    expect(mountRow().findAllComponents(GcRefChip)).toHaveLength(0)
  })

  it('emits the commit sha on click and marks the selected row', async () => {
    const wrapper = mountRow([], true)
    expect(wrapper.attributes('data-selected')).toBe('true')
    await wrapper.trigger('click')
    expect(wrapper.emitted('select')).toEqual([[childCommit.sha]])
  })
})

describe('GcUncommittedRow', () => {
  it('pins the working tree above the graph with its change count', async () => {
    const wrapper = mount(GcUncommittedRow, { props: { changeCount: CHANGE_COUNT, selected: false } })
    expect(wrapper.attributes('data-uncommitted-row')).toBeDefined()
    expect(wrapper.attributes('data-selected')).toBe('false')
    expect(wrapper.text()).toContain(GRAPH_WORKSPACE_COPY.wip)
    expect(wrapper.text()).toContain(SHELL_COPY.changes(CHANGE_COUNT))

    await wrapper.trigger('click')
    expect(wrapper.emitted('select')).toHaveLength(1)
  })

  it('marks itself selected when the working tree is the active surface', () => {
    const wrapper = mount(GcUncommittedRow, { props: { changeCount: 0, selected: true } })
    expect(wrapper.attributes('data-selected')).toBe('true')
    expect(wrapper.classes()).toContain('bg-acbg')
  })
})
