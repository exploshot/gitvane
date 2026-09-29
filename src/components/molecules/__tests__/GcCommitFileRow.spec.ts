import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcCommitFileRow from '@/components/molecules/GcCommitFileRow.vue'
import { DIFF_FILE_STATS } from '@/constants/diffFileStats'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'

describe('GcCommitFileRow', () => {
  it('announces the current file and retains its full path beside the basename presentation', async () => {
    const path = 'src/components/molecules/row.vue'
    const file = { oldPath: null, newPath: path, status: 'added' as const }
    const wrapper = mount(GcCommitFileRow, { props: { file, path, selected: true } })
    expect(wrapper.get('button').attributes('aria-current')).toBe('true')
    expect(wrapper.get('[data-file-basename]').text()).toBe('row.vue')
    expect(wrapper.get('[data-file-directory]').text()).toBe('src/components/molecules/')
    expect(wrapper.get('.sr-only').text()).toBe(path)
    expect(wrapper.get(`[title="${path}"]`).attributes('title')).toBe(path)
    await wrapper.setProps({ selected: false })
    expect(wrapper.get('button').attributes('aria-current')).toBeUndefined()
  })

  it('shows a selectable metadata row without inventing unloaded line counts', async () => {
    const file = { oldPath: null, newPath: 'vendor/source.ts', status: 'added' as const }
    const wrapper = mount(GcCommitFileRow, { props: { file, path: 'vendor/source.ts', selected: false } })
    expect(wrapper.text()).toContain('vendor/source.ts')
    expect(wrapper.text()).toContain('…')
    expect(wrapper.findAll('[data-diff-additions], [data-diff-deletions]')).toHaveLength(0)
    await wrapper.get('button').trigger('click')
    expect(wrapper.emitted('select')).toEqual([['vendor/source.ts']])
    await wrapper.setProps({ stats: { kind: 'ready', path: 'vendor/source.ts', additions: 12, deletions: 3, binary: false } })
    expect(wrapper.get('[data-diff-additions]').text()).toBe('+12')
    expect(wrapper.get('[data-diff-deletions]').text()).toBe('−3')
    await wrapper.setProps({ stats: { kind: 'unavailable', path: 'vendor/source.ts', reason: 'File was removed' } })
    expect(wrapper.get('[title="File was removed"]').text()).toBe('—')
    expect(wrapper.findAll('[data-diff-additions], [data-diff-deletions]')).toHaveLength(0)
    await wrapper.setProps({ stats: { kind: 'ready', path: 'vendor/source.ts', additions: 0, deletions: 0, binary: true } })
    expect(wrapper.text()).toContain('Binary')
    expect(wrapper.findAll('[data-diff-additions], [data-diff-deletions]')).toHaveLength(0)
    await wrapper.setProps({ file: diffFile })
    expect(wrapper.findAll('[data-diff-additions], [data-diff-deletions]')).toHaveLength(2)
  })
  it('marks retained counts as updating without replacing their visible values', async () => {
    const file = { oldPath: null, newPath: 'source.ts', status: 'added' as const }
    const wrapper = mount(GcCommitFileRow, { props: { file, path: 'source.ts', selected: false,
      stats: { kind: 'ready', path: 'source.ts', additions: 12, deletions: 3, binary: false }, updating: true } })
    expect(wrapper.get('[data-diff-additions]').text()).toBe('+12')
    expect(wrapper.get('[data-diff-deletions]').text()).toBe('−3')
    expect(wrapper.get('[data-diff-counts-updating]').attributes('aria-label')).toBe(DIFF_FILE_STATS.updating)
    await wrapper.setProps({ updating: false })
    expect(wrapper.find('[data-diff-counts-updating]').exists()).toBe(false)
    expect(wrapper.get('[data-diff-additions]').text()).toBe('+12')
  })

})
