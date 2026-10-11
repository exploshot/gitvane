import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, expect, it } from 'vitest'

import GcConflictMergedEditor from '@/components/molecules/GcConflictMergedEditor.vue'
import GcConflictSidePane from '@/components/molecules/GcConflictSidePane.vue'
import type { ConflictHunkText } from '@/composables/useConflicts'
import { CONFLICT_LINE_PAIR_CELL_BUDGET, CONFLICT_SIDE_TONES, CONFLICT_WORD_DIFF_TOKEN_BUDGET, CONFLICT_WORD_TOKENS } from '@/constants/conflict'

enableAutoUnmount(afterEach)

const PATH = 'src/example.ts'
const LARGE_FILE_LINE_COUNT = 10_000
const LARGE_HUNK_LINE_COUNT = 63
const LARGE_HUNK_TOKEN_COUNT = 511

function side(text: string, compareText: string) {
  return mount(GcConflictSidePane, {
    props: { side: 'ours', text, compareText, binary: false, action: null, active: false },
  })
}

function editor(ours: string, hunks: ConflictHunkText[], theirs = ours,
  oursProvenance: ('common' | 'ours')[] = Array.from({ length: ours.length === 0 ? 0
    : ours.split('\n').length - Number(ours.endsWith('\n')) }, () => 'common' as const),
  theirsProvenance: ('common' | 'theirs')[] = Array.from({ length: theirs.length === 0 ? 0
    : theirs.split('\n').length - Number(theirs.endsWith('\n')) }, () => 'common' as const)) {
  function ranges(text: string, side: 'ours' | 'theirs') {
    const offsets = [0]
    for (let index = 0; index < text.length; index++) {
      if (text[index] === '\n') offsets.push(index + 1)
    }
    return hunks.map((part) => ({
      start: offsets[side === 'ours' ? part.oursStart : part.theirsStart] ?? text.length,
      end: offsets[side === 'ours' ? part.oursEnd : part.theirsEnd] ?? text.length,
    }))
  }
  return mount(GcConflictMergedEditor, {
    props: { path: PATH, text: ours,
      editor: { kind: 'ready' as const, text: ours, ranges: ranges(ours, 'ours'),
        oursRanges: ranges(ours, 'ours'), theirsRanges: ranges(theirs, 'theirs'),
        oursProvenance, theirsProvenance },
      hunks, hunkIndex: 0, choice: null, active: false },
  })
}

async function replaceSelection(wrapper: ReturnType<typeof editor>, start: number, end: number, text: string,
  inputType = 'insertText') {
  const textarea = wrapper.get<HTMLTextAreaElement>('[data-merged-text]')
  textarea.element.setSelectionRange(start, end)
  const before = new InputEvent('beforeinput', { bubbles: true, inputType })
  textarea.element.dispatchEvent(before)
  textarea.element.value = textarea.element.value.slice(0, start) + text + textarea.element.value.slice(end)
  await textarea.trigger('input')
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

it('emphasizes a changed word in two ordinary 12-word lines', () => {
  const left = 'one two three four five six seven eight nine ten eleven twelve'
  const right = left.replace('eleven', 'different')
  expect(side(left, right).findAll('[data-word-change]').map((word) => word.text())).toEqual(['eleven'])
})

it('emphasizes a changed token in a 200-token pair', () => {
  const words = Array.from({ length: 100 }, (_, index) => `word${index}`)
  const left = `${words.join(' ')}!`
  const right = `${words.map((word, index) => index === 50 ? 'changed' : word).join(' ')}!`
  expect(side(left, right).findAll('[data-word-change]').map((word) => word.text())).toEqual(['word50'])
})

it('emphasizes whole lines when a 63-line hunk has unrelated 511-token pairs', () => {
  const ours = '!'.repeat(LARGE_HUNK_TOKEN_COUNT)
  const theirs = '?'.repeat(LARGE_HUNK_TOKEN_COUNT)
  const lines = Array.from({ length: LARGE_HUNK_LINE_COUNT }, () => ours)
  const comparisons = Array.from({ length: LARGE_HUNK_LINE_COUNT }, () => theirs)
  expect(ours.match(CONFLICT_WORD_TOKENS)).toHaveLength(LARGE_HUNK_TOKEN_COUNT)
  expect(theirs.match(CONFLICT_WORD_TOKENS)).toHaveLength(LARGE_HUNK_TOKEN_COUNT)
  const wrapper = side(lines.join('\n'), comparisons.join('\n'))
  expect(wrapper.findAll('[data-conflict-line]')).toHaveLength(LARGE_HUNK_LINE_COUNT)
  expect(wrapper.findAll('[data-word-change]').map((segment) => segment.text())).toEqual(lines)
})

it('uses line tint for a pair exceeding the token budget before alignment', () => {
  const line = 'word '.repeat(CONFLICT_WORD_DIFF_TOKEN_BUDGET)
  const wrapper = side(line, line.replaceAll('word', 'other'))
  expect(wrapper.findAll('[data-conflict-line]')).toHaveLength(1)
  expect(wrapper.findAll('[data-word-change]')).toHaveLength(0)
  expect(wrapper.get('[data-conflict-line]').classes()).toContain('bg-ours-bg')
})

it('aligns changed lines after an inserted line and leaves the insertion unpaired', () => {
  const wrapper = side('inserted\nvalue=abc', 'value=def')
  expect(wrapper.findAll('[data-conflict-line]')).toHaveLength(2)
  expect(wrapper.findAll('[data-word-change]').map((word) => word.text())).toEqual(['abc'])
  expect(wrapper.findAll('[data-conflict-line]')[0]?.find('[data-word-change]').exists()).toBe(false)
})

it('keeps line tint only when line alignment exceeds its hunk budget', () => {
  const lines = Array.from({ length: Math.floor(Math.sqrt(CONFLICT_LINE_PAIR_CELL_BUDGET)) }, (_, index) => `value=${index}`)
  const wrapper = side(lines.join('\n'), lines.map((line) => line.replace('value', 'other')).join('\n'))
  expect(wrapper.findAll('[data-word-change]')).toHaveLength(0)
  expect(wrapper.get('[data-conflict-line]').classes()).toContain('bg-ours-bg')
})

it('uses structural ranges when an old to repeat change precedes a later repeated hunk', () => {
  const wrapper = editor('repeat\nprefix\nrepeat\nend\n',
    [hunk('repeat\n', 'changed\n', 2, 3)])
  const rows = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(rows[0]?.attributes('data-provenance')).toBe('common')
  expect(rows[2]?.attributes('data-provenance')).toBe('unresolved')
  expect(rows[2]?.attributes('data-active-hunk')).toBe('')
})

it('anchors identical fragments by supplied ranges and hunk order', async () => {
  const wrapper = editor('head\nrepeat\nmiddle\nrepeat\ntail\n', [
    hunk('repeat\n', 'new-a\n', 1, 2),
    hunk('repeat\n', 'new-b\n', 3, 4),
  ])
  const rows = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(rows[1]?.attributes('data-provenance')).toBe('unresolved')
  expect(rows[3]?.attributes('data-provenance')).toBe('unresolved')
  await wrapper.setProps({ hunkIndex: 1 })
  expect(wrapper.get('[data-active-hunk]').element).toBe(rows[3]?.element)
})

it('labels accepted hunk lines by the chosen side and surrounding lines as common', async () => {
  const wrapper = editor('common\nours\nend', [hunk('ours\n', 'theirs\n', 1, 2)], 'common\ntheirs\nend')
  await wrapper.setProps({ choice: 'ours' })
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]').map((row) => row.attributes('data-provenance')))
    .toEqual(['common', 'ours', 'common'])
  await wrapper.setProps({ choice: 'theirs', text: 'common\ntheirs\nend' })
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]').map((row) => row.attributes('data-provenance')))
    .toEqual(['common', 'theirs', 'common'])
})

it('labels side-only context outside the accepted hunk', async () => {
  const ours = 'head\nours-context\nours\nend\n'
  const theirs = 'head\ntheirs-context\ntheirs\nend\n'
  const wrapper = editor(ours, [hunk('ours\n', 'theirs\n', 2, 3)], theirs,
    ['common', 'ours', 'ours', 'common'], ['common', 'theirs', 'theirs', 'common'])
  await wrapper.setProps({ choice: 'ours' })
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]').map((row) => row.attributes('data-provenance')))
    .toEqual(['common', 'ours', 'ours', 'common', 'common'])
  await wrapper.setProps({ choice: 'theirs', text: theirs })
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]').map((row) => row.attributes('data-provenance')))
    .toEqual(['common', 'theirs', 'theirs', 'common', 'common'])
})

it('uses stage ranges when surrounding lines differ from the working merge', async () => {
  const working = 'head\ninserted\nshared\nours\ntail\n'
  const ours = 'head\nshared\nours\ntail\n'
  const theirs = 'head\ninserted\nshared\ntheirs\ntail\n'
  const wrapper = mount(GcConflictMergedEditor, {
    props: { path: PATH, text: working, choice: null, active: false, hunkIndex: 0,
      hunks: [hunk('ours\n', 'theirs\n', 2, 3, 3, 4)],
      editor: { kind: 'ready', text: working,
        ranges: [{ start: working.indexOf('ours'), end: working.indexOf('tail') }],
        oursRanges: [{ start: ours.indexOf('ours'), end: ours.indexOf('tail') }],
        theirsRanges: [{ start: theirs.indexOf('theirs'), end: theirs.indexOf('tail') }],
        oursProvenance: ['common', 'common', 'ours', 'common'],
        theirsProvenance: ['common', 'theirs', 'common', 'theirs', 'common'],
      },
    },
  })
  await wrapper.setProps({ text: ours, choice: 'ours' })
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]').map((row) => row.attributes('data-provenance')))
    .toEqual(['common', 'common', 'ours', 'common', 'common'])
  expect(wrapper.emitted('provenance')?.at(-1)?.[0]).toEqual(['ours'])
  await wrapper.setProps({ text: theirs, choice: 'theirs' })
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]').map((row) => row.attributes('data-provenance')))
    .toEqual(['common', 'theirs', 'common', 'theirs', 'common', 'common'])
  expect(wrapper.emitted('provenance')?.at(-1)?.[0]).toEqual(['theirs'])
})

it('marks an empty hunk at its boundary and navigates to the next hunk', async () => {
  const wrapper = editor('head\nmiddle\nours\ntail\n', [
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
  const wrapper = editor('head\ntail', [hunk('', 'incoming\n', 1, 1, 1, 2)])
  expect(wrapper.findAll('[data-insertion-marker]')).toHaveLength(1)
  await replaceSelection(wrapper, 'head\n'.length, 'head\n'.length, 'inserted\n')
  await wrapper.setProps({ text: 'head\ninserted\ntail', choice: 'merged' })
  expect(wrapper.findAll('[data-insertion-marker]')).toHaveLength(0)
  expect(wrapper.find('[data-active-hunk]').exists()).toBe(false)
})

it('marks an empty hunk at end of file', () => {
  const wrapper = editor('head', [hunk('', 'incoming', 1, 1, 1, 2)])
  expect(wrapper.get('[data-insertion-marker]').attributes('data-active-hunk')).toBe('')
})

it('renders one insertion marker for an empty result', () => {
  const wrapper = editor('', [hunk('', 'incoming', 0, 0, 0, 1)])
  expect(wrapper.findAll('[data-insertion-marker]')).toHaveLength(1)
})

it('resolves an intersected region and shifts a later hunk through an edit', async () => {
  const wrapper = editor('head\none\nmiddle\ntwo\ntail\n', [
    hunk('one\n', 'red\n', 1, 2), hunk('two\n', 'blue\n', 3, 4),
  ])
  await replaceSelection(wrapper, 'head\n'.length, 'head\none\n'.length, 'manual\n')
  await wrapper.setProps({ text: 'head\nmanual\nmiddle\ntwo\ntail\n', choice: 'merged' })
  const rows = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(rows[1]?.attributes('data-provenance')).toBe('manual')
  expect(rows[3]?.attributes('data-provenance')).toBe('unresolved')
  await wrapper.setProps({ hunkIndex: 1 })
  expect(wrapper.get('[data-active-hunk]').text()).toContain('two')
})

it('keeps the other hunk unresolved when undo has no selection range', async () => {
  const original = 'head\none\nmiddle\ntwo\ntail\n'
  const edited = 'head\nmanual\nmiddle\ntwo\ntail\n'
  const wrapper = editor(original, [hunk('one\n', 'red\n', 1, 2), hunk('two\n', 'blue\n', 3, 4)])
  await replaceSelection(wrapper, original.indexOf('one'), original.indexOf('one') + 'one'.length, 'manual')
  await wrapper.setProps({ text: edited, choice: 'merged' })
  const textarea = wrapper.get<HTMLTextAreaElement>('[data-merged-text]')
  textarea.element.value = original
  await textarea.trigger('input')
  await wrapper.setProps({ text: original, choice: 'merged' })
  expect(wrapper.emitted('provenance')?.at(-1)?.[0]).toEqual(['manual', 'unresolved'])
})

it('keeps the original hunk unresolved when a duplicate line is inserted before it', async () => {
  const original = 'head\nrepeat\ntail\n'
  const wrapper = editor(original, [hunk('repeat\n', 'changed\n', 1, 2)])
  await replaceSelection(wrapper, 'head\n'.length, 'head\n'.length, 'repeat\n')
  await wrapper.setProps({ text: 'head\nrepeat\nrepeat\ntail\n', choice: 'merged' })
  const rows = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(rows[1]?.attributes('data-provenance')).toBe('manual')
  expect(rows[2]?.attributes('data-provenance')).toBe('unresolved')
})

it.each([
  ['deleteContentBackward', 3, 2, 3],
  ['deleteContentForward', 3, 3, 4],
  ['deleteWordBackward', 6, 0, 6],
  ['deleteWordForward', 0, 0, 6],
  ['deleteSoftLineBackward', 6, 0, 6],
  ['deleteSoftLineForward', 0, 0, 6],
  ['deleteHardLineBackward', 6, 0, 6],
  ['deleteHardLineForward', 0, 0, 6],
] as const)('keeps the hunk unresolved after collapsed %s', async (inputType, caret, start, end) => {
  const original = 'prefix\nhunk\nsuffix'
  const wrapper = editor(original, [hunk('hunk\n', 'other\n', 1, 2)])
  const next = original.slice(0, start) + original.slice(end)
  const textarea = wrapper.get<HTMLTextAreaElement>('[data-merged-text]')
  textarea.element.setSelectionRange(caret, caret)
  textarea.element.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, inputType }))
  textarea.element.value = next
  await textarea.trigger('input')
  await wrapper.setProps({ text: next, choice: 'merged' })
  expect(wrapper.get('[data-hunk-summary]').text()).toContain('1 unresolved hunk')
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]')
    .filter((row) => row.attributes('data-provenance') === 'unresolved')).toHaveLength(1)
})

it.each([
  ['😀', 'deleteContentBackward', false],
  ['😀', 'deleteContentForward', false],
  ['😀', 'deleteContentBackward', true],
  ['😀', 'deleteContentForward', true],
  ['e\u0301', 'deleteContentBackward', false],
  ['e\u0301', 'deleteContentForward', false],
  ['e\u0301', 'deleteContentBackward', true],
  ['e\u0301', 'deleteContentForward', true],
] as const)('tracks %s %s inside=%s', async (sequence, inputType, inside) => {
  const original = `before${sequence}\ninside${sequence}\nafter`
  const start = inside ? `before${sequence}\ninside`.length : 'before'.length
  const caret = inputType === 'deleteContentBackward' ? start + sequence.length : start
  const next = original.slice(0, start) + original.slice(start + sequence.length)
  const wrapper = editor(original, [hunk(`inside${sequence}\n`, 'different\n', 1, 2)])
  const textarea = wrapper.get<HTMLTextAreaElement>('[data-merged-text]')
  textarea.element.setSelectionRange(caret, caret)
  textarea.element.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, inputType }))
  textarea.element.value = next
  await textarea.trigger('input')
  await wrapper.setProps({ text: next, choice: 'merged' })
  expect(wrapper.get('[data-hunk-summary]').text()).toContain(inside ? '0 unresolved hunks' : '1 unresolved hunk')
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]')[1]?.attributes('data-provenance'))
    .toBe(inside ? 'manual' : 'unresolved')
})

it.each(['deleteWordBackward', 'deleteWordForward', 'deleteSoftLineBackward',
  'deleteSoftLineForward', 'deleteHardLineBackward', 'deleteHardLineForward'])('uses target ranges for %s', async (inputType) => {
  const original = 'prefix\nhunk\nsuffix'
  const wrapper = editor(original, [hunk('hunk\n', 'other\n', 1, 2)])
  const next = original.slice(0, 1) + original.slice(6)
  const textarea = wrapper.get<HTMLTextAreaElement>('[data-merged-text]')
  textarea.element.setSelectionRange(3, 3)
  const before = new InputEvent('beforeinput', { bubbles: true, inputType })
  Object.defineProperty(before, 'getTargetRanges', { value: () => [{ startOffset: 1, endOffset: 6 }] })
  textarea.element.dispatchEvent(before)
  textarea.element.value = next
  await textarea.trigger('input')
  await wrapper.setProps({ text: next, choice: 'merged' })
  expect(wrapper.get('[data-hunk-summary]').text()).toContain('1 unresolved hunk')
})

it('resets every hunk to a whole-file side even when surrounding text differs', async () => {
  const chosen = 'changed\nextra\ntheirs-a\nmiddle\ntheirs-b\nend'
  const wrapper = editor('head\nours-a\nmiddle\nours-b\nend', [
    hunk('ours-a\n', 'theirs-a\n', 1, 2, 2, 3), hunk('ours-b\n', 'theirs-b\n', 3, 4, 4, 5),
  ], chosen, ['ours', 'common', 'common', 'common', 'common'],
  ['theirs', 'theirs', 'common', 'common', 'common', 'common'])
  await wrapper.setProps({ choice: 'theirs', text: chosen })
  expect(wrapper.find('[data-merged-unavailable]').exists()).toBe(false)
  expect(wrapper.get<HTMLTextAreaElement>('[data-merged-text]').element.value).toBe(chosen)
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]').map((row) => row.attributes('data-provenance')))
    .toEqual(['theirs', 'theirs', 'theirs', 'common', 'theirs', 'common'])
  expect(wrapper.get('[data-hunk-summary]').text()).toContain('0 unresolved hunks')
  await wrapper.setProps({ choice: 'merged' })
  await replaceSelection(wrapper, chosen.indexOf('theirs-a'), chosen.indexOf('theirs-a') + 'theirs-a'.length, 'manual')
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]')[2]?.attributes('data-provenance')).toBe('manual')
  expect(wrapper.get('[data-choose="merged"]').attributes('disabled')).toBeUndefined()
})

it('marks both hunks edited when a selection spanning them is pasted over', async () => {
  const original = 'head\none\nmiddle\ntwo\ntail\n'
  const wrapper = editor(original, [
    hunk('one\n', 'red\n', 1, 2), hunk('two\n', 'blue\n', 3, 4),
  ])
  await replaceSelection(wrapper, 'head\n'.length, 'head\none\nmiddle\ntwo\n'.length, 'pasted\n')
  await wrapper.setProps({ text: 'head\npasted\ntail\n', choice: 'merged' })
  expect(wrapper.findAll('[data-merged-mirror] [data-provenance]')
    .filter((row) => row.attributes('data-provenance') === 'unresolved')).toHaveLength(0)
  expect(wrapper.get('[data-merged-mirror]').text()).toContain('pasted')
})

it('uses common provenance without a base for an add/add conflict', () => {
  const wrapper = editor('common\nours\n', [hunk('ours\n', 'theirs\n', 1, 2)])
  expect(wrapper.findAll('[data-merged-mirror] [title="Base"]')).toHaveLength(0)
  expect(wrapper.findAll('[data-merged-mirror] [title="Common"]')).toHaveLength(2)
})

it('keeps unchanged interior lines common in a 10k-line file', () => {
  const lines = Array.from({ length: LARGE_FILE_LINE_COUNT }, (_, index) => `common-${index}`)
  lines[0] = 'ours-first'
  lines[LARGE_FILE_LINE_COUNT - 1] = 'ours-last'
  const ours = lines.join('\n')
  const theirs = [
    'theirs-first', ...lines.slice(1, LARGE_FILE_LINE_COUNT - 1), 'theirs-last',
  ].join('\n')
  const wrapper = editor(ours, [
    hunk('ours-first\n', 'theirs-first\n', 0, 1),
    hunk('ours-last', 'theirs-last', LARGE_FILE_LINE_COUNT - 1, LARGE_FILE_LINE_COUNT),
  ])
  const rows = wrapper.findAll('[data-merged-mirror] [data-provenance]')
  expect(rows).toHaveLength(LARGE_FILE_LINE_COUNT)
  expect(rows[0]?.attributes('data-provenance')).toBe('unresolved')
  expect(rows[Math.floor(LARGE_FILE_LINE_COUNT / 2)]?.attributes('data-provenance')).toBe('common')
  expect(rows[LARGE_FILE_LINE_COUNT - 1]?.attributes('data-provenance')).toBe('unresolved')
})

it('uses no ancestor word emphasis token', () => {
  expect(Object.keys(CONFLICT_SIDE_TONES.ancestor)).not.toContain('emphasis')
})
