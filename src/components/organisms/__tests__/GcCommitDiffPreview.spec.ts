import { nextTick } from 'vue'
import { shallowMount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcCommitDiffPreview from '@/components/organisms/GcCommitDiffPreview.vue'
import GcImageComparison from '@/components/organisms/GcImageComparisonLoader.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import type { DiffFile } from '@/types/generated/bindings'

function textDiff(path: string): DiffFile {
  return { context: null, contextUnavailableReason: null, oldPath: path, newPath: path,
    status: 'modified', binary: false, oldBlob: { oid: 'a'.repeat(40), bytes: 8 },
    newBlob: { oid: 'b'.repeat(40), bytes: 12 },
    hunks: [{ header: '@@ -1 +1 @@', oldStart: 1, oldLines: 1, newStart: 1,
      newLines: 1, selection: null, lines: [
        { origin: 'deletion', oldLineno: 1, newLineno: null, content: 'before', rawContent: [] },
        { origin: 'addition', oldLineno: null, newLineno: 1, content: 'after', rawContent: [] },
      ] }] } as DiffFile
}

describe('GcCommitDiffPreview image fallback', () => {
  it('keeps text hunks visible for a text file named png', () => {
    const file = textDiff('notes.png')
    const wrapper = shallowMount(GcCommitDiffPreview, { props: { file, path: 'notes.png' } })
    expect(file.hunks.length).toBeGreaterThan(0)
    expect(wrapper.findAllComponents(GcImageComparison)).toHaveLength(0)
    expect(wrapper.findAllComponents(GcVirtualDiff)).toHaveLength(1)
  })

  it('restores text hunks when SVG content is unsupported', async () => {
    const file = textDiff('notes.svg')
    const wrapper = shallowMount(GcCommitDiffPreview, { props: { file, path: 'notes.svg' } })
    expect(file.hunks.length).toBeGreaterThan(0)
    expect(wrapper.findAllComponents(GcImageComparison)).toHaveLength(1)
    wrapper.getComponent(GcImageComparison).vm.$emit('unsupported')
    await nextTick()
    expect(wrapper.findAllComponents(GcImageComparison)).toHaveLength(0)
    expect(wrapper.findAllComponents(GcVirtualDiff)).toHaveLength(1)
  })
})
