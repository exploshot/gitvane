import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, expect, it } from 'vitest'

import GcConflictMergedEditor from '@/components/molecules/GcConflictMergedEditor.vue'
import GcConflictSidePane from '@/components/molecules/GcConflictSidePane.vue'
import type { ConflictHunkText } from '@/composables/useConflicts'
import { CONFLICT_ALIGNMENT_CELL_BUDGET, CONFLICT_SIDE_TONES } from '@/constants/conflict'

enableAutoUnmount(afterEach)

const PATH = 'src/example.ts'

function side(text: string, compareText: string) {
  return mount(GcConflictSidePane, {
    props: { side: 'ours', text, compareText, binary: false, action: null, active: false },
  })
}

function editor(ours: string, theirs: string, ancestor: string, hunks: ConflictHunkText[]) {
  return mount(GcConflictMergedEditor, {
    props: { path: PATH, text: ours, ours, theirs, ancestor, hunks, hunkIndex: 0, choice: null, active: false },
  })
}

it('aligns changed lines after an insertion and preserves unchanged words in separate edits', () => {
  const wrapper = side('first alpha\ninserted words\nstable common\nsecond delta',
    'first beta\nstable common\nsecond gamma')
  const lines = wrapper.findAll('[data-conflict-line]')
  expect(lines).toHaveLength(4)
  expect(lines.map((line) => line.findAll('[data-word-change]').map((word) => word.text()))).toEqual([
    ['alpha'], ['inserted', 'words'], [], ['delta'],
  ])
})

it('uses token alignment within a changed line with multiple separate edits', () => {
  const wrapper = side('one kept two kept three', 'ONE kept TWO kept three')
  expect(wrapper.findAll('[data-word-change]').map((word) => word.text())).toEqual(['one', 'two'])
})

it('emphasizes only a changed value next to punctuation', () => {
  const wrapper = side('baselineCommit="abc"', 'baselineCommit="def"')
  expect(wrapper.findAll('[data-word-change]').map((word) => word.text())).toEqual(['abc'])
})

it('falls back to line tint without word emphasis beyond the alignment budget', () => {
  const lineCount = Math.ceil(Math.sqrt(CONFLICT_ALIGNMENT_CELL_BUDGET))
  const ours = Array.from({ length: lineCount }, (_, index) => `ours-${index}`).join('\n')
  const theirs = Array.from({ length: lineCount }, (_, index) => `theirs-${index}`).join('\n')
  const wrapper = side(ours, theirs)
  expect(wrapper.findAll('[data-conflict-line]')).toHaveLength(lineCount)
  expect(wrapper.findAll('[data-word-change]')).toHaveLength(0)
  expect(wrapper.get('[data-conflict-line]').classes()).toContain('bg-ours-bg')
})

it('anchors a repeated hunk at its changed occurrence', () => {
  const wrapper = editor('repeat\nprefix\nrepeat\nend\n', 'repeat\nprefix\nchanged\nend\n',
    'repeat\nprefix\nold\nend\n', [{ ancestor: 'old\n', ours: 'repeat\n', theirs: 'changed\n' }])
  const lines = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(lines).toHaveLength(5)
  expect(lines[0]?.attributes('data-active-hunk')).toBeUndefined()
  expect(lines[2]?.attributes('data-active-hunk')).toBe('')
  expect(lines[0]?.attributes('data-provenance')).toBe('ancestor')
  expect(lines[2]?.attributes('data-provenance')).toBe('unresolved')
})

it('anchors identical changed fragments in hunk order', async () => {
  const hunks = [
    { ancestor: 'old-a\n', ours: 'repeat\n', theirs: 'new-a\n' },
    { ancestor: 'old-b\n', ours: 'repeat\n', theirs: 'new-b\n' },
  ]
  const wrapper = editor('head\nrepeat\nmiddle\nrepeat\ntail\n',
    'head\nnew-a\nmiddle\nnew-b\ntail\n', 'head\nold-a\nmiddle\nold-b\ntail\n', hunks)
  const lines = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(lines[1]?.attributes('data-provenance')).toBe('unresolved')
  expect(lines[3]?.attributes('data-provenance')).toBe('unresolved')
  expect(lines[1]?.attributes('data-active-hunk')).toBe('')
  await wrapper.setProps({ hunkIndex: 1 })
  expect(wrapper.find('[data-active-hunk]').element).toBe(lines[3]?.element)
})

it('marks an empty hunk at its insertion line and navigates to the next hunk', async () => {
  const hunks = [
    { ancestor: 'removed\n', ours: '', theirs: 'incoming\n' },
    { ancestor: 'old\n', ours: 'ours\n', theirs: 'theirs\n' },
  ]
  const wrapper = editor('head\nmiddle\nours\ntail\n',
    'head\nincoming\nmiddle\ntheirs\ntail\n',
    'head\nremoved\nmiddle\nold\ntail\n', hunks)
  const marker = wrapper.get('[data-insertion-marker]')
  expect(marker.attributes('data-provenance')).toBe('unresolved')
  expect(marker.attributes('data-active-hunk')).toBe('')
  expect(marker.classes()).toContain('h-0')
  expect(marker.element.nextElementSibling?.textContent).toContain('middle')
  await wrapper.setProps({ hunkIndex: 1 })
  expect(marker.attributes('data-active-hunk')).toBeUndefined()
  expect(wrapper.get('[data-active-hunk]').text()).toContain('ours')
})

it('marks an empty theirs hunk using its ancestor insertion line', () => {
  const wrapper = mount(GcConflictMergedEditor, {
    props: {
      path: PATH, text: 'head\ntail', ours: null, theirs: 'head\ntail',
      ancestor: 'head\nremoved\ntail',
      hunks: [{ ancestor: 'removed', ours: '', theirs: '' }],
      hunkIndex: 0, choice: null, active: false,
    },
  })
  const marker = wrapper.get('[data-insertion-marker]')
  expect(marker.attributes('data-provenance')).toBe('unresolved')
  expect(marker.element.nextElementSibling?.textContent).toContain('tail')
})

it('shows an insertion marker when the empty hunk is at end of file', () => {
  const wrapper = editor('head', 'head\nincoming', 'head\nremoved',
    [{ ancestor: 'removed', ours: '', theirs: 'incoming' }])
  const marker = wrapper.get('[data-insertion-marker]')
  expect(marker.attributes('data-active-hunk')).toBe('')
  expect(marker.attributes('data-provenance')).toBe('unresolved')
})

it('removes a multi-line hunk highlight when its source text is replaced', async () => {
  const wrapper = editor('head\none\ntwo\ntail\n', 'head\nred\nblue\ntail\n',
    'head\nold-a\nold-b\ntail\n', [{ ancestor: 'old-a\nold-b\n', ours: 'one\ntwo\n', theirs: 'red\nblue\n' }])
  expect(wrapper.findAll('[data-provenance="unresolved"]')).toHaveLength(2)
  await wrapper.get('[data-merged-text]').setValue('head\nmanual\ntail\n')
  expect(wrapper.find('[data-active-hunk]').exists()).toBe(false)
  expect(wrapper.findAll('[data-provenance="unresolved"]')).toHaveLength(0)
  expect(wrapper.findAll('[data-provenance="manual"]')).toHaveLength(1)
})

it('invalidates a hunk when a character is inserted at the start of its line', async () => {
  const wrapper = editor('head\nours\ntail\n', 'head\ntheirs\ntail\n',
    'head\nold\ntail\n', [{ ancestor: 'old\n', ours: 'ours\n', theirs: 'theirs\n' }])
  const textarea = wrapper.get<HTMLTextAreaElement>('[data-merged-text]')
  const insertion = 'head\n'.length
  textarea.element.setSelectionRange(insertion, insertion)
  await textarea.trigger('beforeinput')
  await textarea.setValue('head\nXours\ntail\n')
  await wrapper.setProps({ text: 'head\nXours\ntail\n', choice: 'merged' })
  expect(wrapper.find('[data-active-hunk]').exists()).toBe(false)
  expect(wrapper.findAll('[data-provenance="manual"]')).toHaveLength(1)
})

it('marks an inserted duplicate as manual after accepting a side', async () => {
  const wrapper = editor('shared\nours\nend\n', 'shared\ntheirs\nend\n',
    'shared\nold\nend\n', [{ ancestor: 'old\n', ours: 'ours\n', theirs: 'theirs\n' }])
  await wrapper.setProps({ choice: 'ours' })
  await wrapper.get('[data-merged-text]').setValue('shared\nours\nend\nshared\nours\n')
  await wrapper.setProps({ text: 'shared\nours\nend\nshared\nours\n', choice: 'merged' })
  const lines = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(lines).toHaveLength(6)
  expect(lines.map((line) => line.attributes('data-provenance'))).toEqual([
    'ancestor', 'ours', 'ancestor', 'manual', 'manual', 'ancestor',
  ])
})

it('keeps a repeated accepted hunk on the original line when an identical line is inserted before it', async () => {
  const wrapper = editor('shared\nours\nend\n', 'shared\ntheirs\nend\n',
    'shared\nold\nend\n', [{ ancestor: 'old\n', ours: 'ours\n', theirs: 'theirs\n' }])
  await wrapper.setProps({ choice: 'ours' })
  const textarea = wrapper.get<HTMLTextAreaElement>('[data-merged-text]')
  const insertion = 'shared\n'.length
  textarea.element.setSelectionRange(insertion, insertion)
  await textarea.trigger('beforeinput')
  await textarea.setValue('shared\nours\nours\nend\n')
  await wrapper.setProps({ text: 'shared\nours\nours\nend\n', choice: 'merged' })
  const lines = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(lines[1]?.attributes('data-provenance')).toBe('manual')
  expect(lines[2]?.attributes('data-provenance')).toBe('ours')
  expect(lines[1]?.attributes('data-active-hunk')).toBeUndefined()
  expect(lines[2]?.attributes('data-active-hunk')).toBe('')
})

it('has no unused ancestor word emphasis token', () => {
  expect(Object.keys(CONFLICT_SIDE_TONES.ancestor)).not.toContain('emphasis')
})
