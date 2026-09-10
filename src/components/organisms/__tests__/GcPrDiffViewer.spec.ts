import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcPrDiffViewer from '@/components/organisms/GcPrDiffViewer.vue'
import GcDiffHunk from '@/components/molecules/GcDiffHunk.vue'
import { REVIEW_DIFF_COPY, REVIEW_DIFF_MODE_OPTIONS } from '@/constants/reviewDiff'
import { useReviewDiffPreferencesStore } from '@/stores/reviewDiffPreferences'
import type { ProviderChangedFile } from '@/types/generated/bindings'

const files: ProviderChangedFile[] = [
  { path: 'src/a.ts', previousPath: null, kind: 'modified', additions: 1, deletions: 1, binary: false, patch: '@@ -1,1 +1,1 @@\n-old\n+new\n' },
  { path: 'src/b.ts', previousPath: null, kind: 'added', additions: 2, deletions: 0, binary: false, patch: '@@ -0,0 +1,2 @@\n+first\n+second\n@@ -9,1 +10,1 @@\n-third\n+fourth\n' },
]

let storage: Map<string, string>

beforeEach(() => {
  setActivePinia(createPinia())
  storage = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: vi.fn((key: string) => storage.get(key) ?? null),
    setItem: vi.fn((key: string, value: string) => { storage.set(key, value) }),
  })
})

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('GcPrDiffViewer', () => {
  it('persists the view-mode toggle across a remount via the shared preferences store', async () => {
    const first = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    const splitOption = REVIEW_DIFF_MODE_OPTIONS.find(option => option.value === 'split')!
    const splitButton = first.findAll('button').find(button => button.text() === splitOption.label)!
    await splitButton.trigger('click')
    expect(useReviewDiffPreferencesStore().mode).toBe('split')
    first.unmount()

    setActivePinia(createPinia())
    const second = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    expect(useReviewDiffPreferencesStore().mode).toBe('split')
    expect(second.get(`[aria-pressed="true"]`).text()).toBe(splitOption.label)
    second.unmount()
  })

  it('navigates files via listbox arrow keys and emits the selected path', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    const listbox = wrapper.get('[role="listbox"]')
    await listbox.trigger('keydown', { key: 'ArrowDown' })
    expect(wrapper.emitted('selectedPath')?.[0]).toEqual(['src/b.ts'])
    await listbox.trigger('keydown', { key: 'End' })
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/b.ts'])
    await listbox.trigger('keydown', { key: 'Home' })
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/a.ts'])
    wrapper.unmount()
  })

  it('navigates files via the previous/next toolbar buttons, wrapping at the ends', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/a.ts' } })
    const previous = wrapper.findAll('button').find(button => button.text() === REVIEW_DIFF_COPY.previousFile)!
    const next = wrapper.findAll('button').find(button => button.text() === REVIEW_DIFF_COPY.nextFile)!
    await next.trigger('click')
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/b.ts'])
    await wrapper.setProps({ selectedPath: 'src/a.ts' })
    await previous.trigger('click')
    expect(wrapper.emitted('selectedPath')?.at(-1)).toEqual(['src/b.ts'])
    wrapper.unmount()
  })

  it('expands hunks by default and collapses a hunk via its details disclosure', async () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files, selectedPath: 'src/b.ts' } })
    const details = wrapper.findAll('details')
    expect(details).toHaveLength(2)
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(2)
    const firstDetails = details[0]!
    firstDetails.element.open = false
    await firstDetails.trigger('toggle')
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(1)
    firstDetails.element.open = true
    await firstDetails.trigger('toggle')
    expect(wrapper.findAllComponents(GcDiffHunk)).toHaveLength(2)
    wrapper.unmount()
  })

  it('never interprets provider-supplied patch content or file paths as HTML', () => {
    const hostile: ProviderChangedFile[] = [
      { path: '<script>document.title="owned"</script>.ts', previousPath: null, kind: 'modified', additions: 1, deletions: 0, binary: false,
        patch: '@@ -1,1 +1,1 @@\n+<script>unsafe()</script>\n' },
    ]
    const wrapper = mount(GcPrDiffViewer, { props: { files: hostile, selectedPath: hostile[0]!.path } })
    expect(wrapper.find('script').exists()).toBe(false)
    expect(wrapper.text()).toContain('<script>unsafe()</script>')
    expect(wrapper.text()).toContain('<script>document.title="owned"</script>.ts')
    wrapper.unmount()
  })

  it('shows the empty-files message when there are no changed files', () => {
    const wrapper = mount(GcPrDiffViewer, { props: { files: [], selectedPath: null } })
    expect(wrapper.text()).toContain(REVIEW_DIFF_COPY.noFiles)
    expect(wrapper.text()).toContain(REVIEW_DIFF_COPY.selectFile)
  })
})
