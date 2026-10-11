import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, expect, it } from 'vitest'

import GcConflictMergedEditor from '@/components/molecules/GcConflictMergedEditor.vue'
import GcConflictSidePane from '@/components/molecules/GcConflictSidePane.vue'
import type { ConflictHunkText } from '@/composables/useConflicts'
import { CONFLICT_SIDE_TONES, CONFLICT_WORD_PAIR_TOKEN_BUDGET } from '@/constants/conflict'

enableAutoUnmount(afterEach)

const PATH = 'src/example.ts'
const LARGE_FILE_LINE_COUNT = 10_000

function side(text: string, compareText: string) {
  return mount(GcConflictSidePane, {
    props: { side: 'ours', text, compareText, binary: false, action: null, active: false },
  })
}

function editor(ours: string, theirs: string, hunks: ConflictHunkText[]) {
  return mount(GcConflictMergedEditor, {
    props: { path: PATH, text: ours, ours, theirs, hunks, hunkIndex: 0, choice: null, active: false },
  })
}

function hunk(ours: string, theirs: string, oursStart: number, oursEnd: number,
  theirsStart = oursStart, theirsEnd = oursEnd): ConflictHunkText {
  return { ancestor: null, ours, theirs, oursStart, oursEnd, theirsStart, theirsEnd }
}

it('tints conflict lines and emphasizes only a changed value next to punctuation', () => {
  const wrapper = side('baselineCommit="abc"', 'baselineCommit="def"')
  expect(wrapper.get('[data-conflict-line]').classes()).toContain('bg-ours-bg')
  expect(wrapper.findAll('[data-word-change]').map((word) => word.text())).toEqual(['abc'])
})

it('emphasizes separate changed words in one hunk line', () => {
  const wrapper = side('one kept two kept three', 'ONE kept TWO kept three')
  expect(wrapper.findAll('[data-word-change]').map((word) => word.text())).toEqual(['one', 'two'])
})

it('uses line tint for a pair exceeding the token budget before alignment', () => {
  const line = 'word '.repeat(CONFLICT_WORD_PAIR_TOKEN_BUDGET)
  const wrapper = side(line, line.replaceAll('word', 'other'))
  expect(wrapper.findAll('[data-conflict-line]')).toHaveLength(1)
  expect(wrapper.findAll('[data-word-change]')).toHaveLength(0)
  expect(wrapper.get('[data-conflict-line]').classes()).toContain('bg-ours-bg')
})

it('uses line tint when a hunk has no one-to-one line pairs', () => {
  const wrapper = side('inserted\nvalue=abc', 'value=def')
  expect(wrapper.findAll('[data-conflict-line]')).toHaveLength(2)
  expect(wrapper.findAll('[data-word-change]')).toHaveLength(0)
})

it('uses structural ranges when an old to repeat change precedes a later repeated hunk', () => {
  const wrapper = editor('repeat\nprefix\nrepeat\nend\n', 'repeat\nprefix\nchanged\nend\n',
    [hunk('repeat\n', 'changed\n', 2, 3)])
  const rows = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(rows[0]?.attributes('data-provenance')).toBe('ancestor')
  expect(rows[2]?.attributes('data-provenance')).toBe('unresolved')
  expect(rows[2]?.attributes('data-active-hunk')).toBe('')
})

it('rejects a hunk range that does not match its structured fragment', () => {
  expect(() => editor('repeat\nother\n', 'repeat\nchanged\n', [hunk('repeat\n', 'changed\n', 1, 2)]))
    .toThrow()
})

it('anchors identical fragments by supplied ranges and hunk order', async () => {
  const wrapper = editor('head\nrepeat\nmiddle\nrepeat\ntail\n', 'head\nnew-a\nmiddle\nnew-b\ntail\n', [
    hunk('repeat\n', 'new-a\n', 1, 2),
    hunk('repeat\n', 'new-b\n', 3, 4),
  ])
  const rows = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(rows[1]?.attributes('data-provenance')).toBe('unresolved')
  expect(rows[3]?.attributes('data-provenance')).toBe('unresolved')
  await wrapper.setProps({ hunkIndex: 1 })
  expect(wrapper.get('[data-active-hunk]').element).toBe(rows[3]?.element)
})

it('labels accepted hunk lines by the chosen side and surrounding lines as base', async () => {
  const wrapper = editor('common\nours\nend', 'common\ntheirs\nend', [hunk('ours\n', 'theirs\n', 1, 2)])
  await wrapper.setProps({ choice: 'ours' })
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]').map((row) => row.attributes('data-provenance')))
    .toEqual(['ancestor', 'ours', 'ancestor'])
  await wrapper.setProps({ choice: 'theirs', text: 'common\ntheirs\nend' })
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]').map((row) => row.attributes('data-provenance')))
    .toEqual(['ancestor', 'theirs', 'ancestor'])
})

it('marks an empty hunk at its boundary and navigates to the next hunk', async () => {
  const wrapper = editor('head\nmiddle\nours\ntail\n', 'head\nincoming\nmiddle\ntheirs\ntail\n', [
    hunk('', 'incoming\n', 1, 1, 1, 2),
    hunk('ours\n', 'theirs\n', 2, 3, 3, 4),
  ])
  const marker = wrapper.get('[data-insertion-marker]')
  expect(marker.attributes('data-provenance')).toBe('unresolved')
  expect(marker.element.nextElementSibling?.textContent).toContain('middle')
  await wrapper.setProps({ hunkIndex: 1 })
  expect(wrapper.get('[data-active-hunk]').text()).toContain('ours')
})

it('resolves a zero-length hunk when text is inserted at its boundary', async () => {
  const wrapper = editor('head\ntail', 'head\nincoming\ntail', [hunk('', 'incoming\n', 1, 1, 1, 2)])
  expect(wrapper.findAll('[data-insertion-marker]')).toHaveLength(1)
  await wrapper.get('[data-merged-text]').setValue('head\ninserted\ntail')
  await wrapper.setProps({ text: 'head\ninserted\ntail', choice: 'merged' })
  expect(wrapper.findAll('[data-insertion-marker]')).toHaveLength(0)
  expect(wrapper.find('[data-active-hunk]').exists()).toBe(false)
})

it('marks an empty hunk at end of file', () => {
  const wrapper = editor('head', 'head\nincoming', [hunk('', 'incoming', 1, 1, 1, 2)])
  expect(wrapper.get('[data-insertion-marker]').attributes('data-active-hunk')).toBe('')
})

it('renders one insertion marker for an empty result', () => {
  const wrapper = editor('', 'incoming', [hunk('', 'incoming', 0, 0, 0, 1)])
  expect(wrapper.findAll('[data-insertion-marker]')).toHaveLength(1)
})

it('resolves an intersected region and shifts a later hunk through an edit', async () => {
  const wrapper = editor('head\none\nmiddle\ntwo\ntail\n', 'head\nred\nmiddle\nblue\ntail\n', [
    hunk('one\n', 'red\n', 1, 2), hunk('two\n', 'blue\n', 3, 4),
  ])
  await wrapper.get('[data-merged-text]').setValue('head\nmanual\nmiddle\ntwo\ntail\n')
  await wrapper.setProps({ text: 'head\nmanual\nmiddle\ntwo\ntail\n', choice: 'merged' })
  const rows = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(rows[1]?.attributes('data-provenance')).toBe('manual')
  expect(rows[3]?.attributes('data-provenance')).toBe('unresolved')
  await wrapper.setProps({ hunkIndex: 1 })
  expect(wrapper.get('[data-active-hunk]').text()).toContain('two')
})

it('keeps unchanged interior lines common in a 10k-line file', () => {
  const lines = Array.from({ length: LARGE_FILE_LINE_COUNT }, (_, index) => `common-${index}`)
  lines[0] = 'ours-first'
  lines[LARGE_FILE_LINE_COUNT - 1] = 'ours-last'
  const ours = lines.join('\n')
  const theirs = [
    'theirs-first', ...lines.slice(1, LARGE_FILE_LINE_COUNT - 1), 'theirs-last',
  ].join('\n')
  const wrapper = editor(ours, theirs, [
    hunk('ours-first\n', 'theirs-first\n', 0, 1),
    hunk('ours-last', 'theirs-last', LARGE_FILE_LINE_COUNT - 1, LARGE_FILE_LINE_COUNT),
  ])
  const rows = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(rows).toHaveLength(LARGE_FILE_LINE_COUNT)
  expect(rows[0]?.attributes('data-provenance')).toBe('unresolved')
  expect(rows[Math.floor(LARGE_FILE_LINE_COUNT / 2)]?.attributes('data-provenance')).toBe('ancestor')
  expect(rows[LARGE_FILE_LINE_COUNT - 1]?.attributes('data-provenance')).toBe('unresolved')
})

it('uses no ancestor word emphasis token', () => {
  expect(Object.keys(CONFLICT_SIDE_TONES.ancestor)).not.toContain('emphasis')
})
