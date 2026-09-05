import { mount, type VueWrapper } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import GcCommitGraphHeader from '@/components/molecules/GcCommitGraphHeader.vue'
import GcCommitGraphRow from '@/components/molecules/GcCommitGraphRow.vue'
import GcUncommittedRow from '@/components/molecules/GcUncommittedRow.vue'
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
  it('names the five mockup columns in order', () => {
    const wrapper = mount(GcCommitGraphHeader)
    const columns = wrapper.findAll('span')
    expect(columns.length).toBeGreaterThan(0)
    expect(columns.map((column) => column.text())).toEqual([
      REPOSITORY_COPY.columnGraph,
      REPOSITORY_COPY.columnCommit,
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
    expect(wrapper.getComponent(GcUserAvatar).props()).toMatchObject({
      initials: 'AL',
      label: childCommit.author.name,
      size: 'row',
    })
    expect(wrapper.text()).toContain(REPOSITORY_COPY.elapsed(ELAPSED_HOURS, 'h'))
    const shortSha = childCommit.sha.slice(0, COMMIT_GRAPH_SHORT_SHA_LENGTH)
    expect(shortSha).toHaveLength(COMMIT_GRAPH_SHORT_SHA_LENGTH)
    expect(wrapper.get('span.font-mono').text()).toBe(shortSha)
  })

  it('renders one chip per supplied ref and none when the commit carries no refs', () => {
    const names = ['main', 'origin/main']
    const refs = [makeBranch(names[0]!, childCommit.sha), makeBranch(names[1]!, childCommit.sha, 'remoteBranch')]
    const wrapper = mountRow(refs)
    const chips = wrapper.findAllComponents(GcRefChip)
    expect(chips.length).toBeGreaterThan(0)
    expect(chips).toHaveLength(refs.length)
    expect(chips.map((chip: VueWrapper<InstanceType<typeof GcRefChip>>) => [chip.props('label'), chip.props('tone')]))
      .toEqual([[names[0], 'untracked'], [names[1], 'remote']])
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
    expect(wrapper.getComponent(GcRefChip).props()).toMatchObject({
      label: REPOSITORY_COPY.uncommitted,
      tone: 'pending',
    })
    expect(wrapper.text()).toContain(SHELL_COPY.changes(CHANGE_COUNT))
    expect(wrapper.text()).toContain(REPOSITORY_COPY.now)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noAuthor)

    await wrapper.trigger('click')
    expect(wrapper.emitted('select')).toHaveLength(1)
  })

  it('marks itself selected when the working tree is the active surface', () => {
    const wrapper = mount(GcUncommittedRow, { props: { changeCount: 0, selected: true } })
    expect(wrapper.attributes('data-selected')).toBe('true')
    expect(wrapper.classes()).toContain('bg-acbg')
  })
})
