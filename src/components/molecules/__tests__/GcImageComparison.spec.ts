import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcImageComparison from '@/components/organisms/GcImageComparisonLoader.vue'
import { IMAGE_PREVIEW_MAX_BYTES } from '@/constants/imageDiff'
import { useSettingsStore } from '@/stores/settings'
import type { DiffFile } from '@/types/generated/bindings'

const { readImageBlob } = vi.hoisted(() => ({ readImageBlob: vi.fn() }))
vi.mock('@/api/ipcCommands', () => ({ commands: { readImageBlob } }))
enableAutoUnmount(afterEach)

const png = [137, 80, 78, 71, 13, 10, 26, 10]
const svg = Array.from(new TextEncoder().encode('<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>'))
const before = { oid: 'a'.repeat(40), bytes: png.length }
const after = { oid: 'b'.repeat(40), bytes: png.length }

function file(oldBlob: typeof before | null = before, newBlob: typeof after | null = after, path = 'image.png'): DiffFile {
  return { oldPath: oldBlob === null ? null : path, newPath: newBlob === null ? null : path,
    status: oldBlob === null ? 'added' : newBlob === null ? 'deleted' : 'modified',
    binary: true, oldBlob, newBlob, hunks: [], context: null, contextUnavailableReason: null } as DiffFile
}

function render(diff: DiffFile, layout: 'split' | 'unified') {
  const pinia = createPinia()
  useSettingsStore(pinia).settings.diffLayout = layout
  return mount(GcImageComparison, { props: { file: diff, repoPath: '/repo' }, global: { plugins: [pinia] } })
}

function assertPopulation(wrapper: ReturnType<typeof render>, diff: DiffFile): void {
  const sourceSides = [diff.oldBlob, diff.newBlob].filter(side => side != null)
  expect(sourceSides.length).toBeGreaterThanOrEqual(1)
  const comparisons = wrapper.findAll('[data-image-comparison]')
  expect(comparisons.length).toBeGreaterThanOrEqual(1)
  const details = wrapper.findAll('[data-image-details]')
  expect(details.length).toBeGreaterThanOrEqual(sourceSides.length)
}

beforeEach(() => {
  readImageBlob.mockReset()
  readImageBlob.mockResolvedValue({ status: 'ok', data: { kind: 'ready', mimeType: 'image/png', bytes: png, size: png.length } })
})

describe('GcImageComparison', () => {
  it('renders split images with both size and dimension changes', async () => {
    const diff = file()
    const wrapper = render(diff, 'split')
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.find('[data-image-split]').exists()).toBe(true)
    expect(wrapper.findAll('img')).toHaveLength(2)
    expect(wrapper.text()).toContain('Size Δ')
    for (const image of wrapper.findAll('img')) {
      Object.defineProperty(image.element, 'naturalWidth', { value: 16 })
      Object.defineProperty(image.element, 'naturalHeight', { value: 12 })
      await image.trigger('load')
    }
    expect(wrapper.text()).toContain('16 × 12 px')
    expect(wrapper.text()).toContain('Dimensions Δ')
  })

  it('renders unified comparison with a swipe control', async () => {
    const diff = file()
    const wrapper = render(diff, 'unified')
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.find('[data-image-unified]').exists()).toBe(true)
    expect(wrapper.findAll('img')).toHaveLength(2)
    expect(wrapper.get('input[type="range"]').attributes('aria-label')).toBe('Reveal after image')
  })

  it.each([
    { name: 'added', oldBlob: null, newBlob: after, side: 'after' },
    { name: 'deleted', oldBlob: before, newBlob: null, side: 'before' },
  ])('renders only the $side side of a $name image', async ({ oldBlob, newBlob, side }) => {
    const diff = file(oldBlob, newBlob)
    const wrapper = render(diff, 'unified')
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.findAll('img')).toHaveLength(1)
    expect(wrapper.get('img').attributes('data-image-side')).toBe(side)
    expect(wrapper.find('input[type="range"]').exists()).toBe(false)
  })

  it('shows a typed oversize state without requesting the blob', async () => {
    const diff = file(null, { ...after, bytes: IMAGE_PREVIEW_MAX_BYTES + 1 })
    const wrapper = render(diff, 'split')
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.text()).toContain('Too large to preview')
    expect(wrapper.findAll('img')).toHaveLength(0)
    expect(readImageBlob).not.toHaveBeenCalled()
  })

  it('renders SVG only inside an img element', async () => {
    readImageBlob.mockResolvedValue({ status: 'ok', data: { kind: 'ready', mimeType: 'image/svg+xml', bytes: svg, size: svg.length } })
    const diff = file(null, { ...after, bytes: svg.length }, 'image.svg')
    const wrapper = render(diff, 'split')
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.findAll('img')).toHaveLength(1)
    expect(wrapper.get('img').attributes('src')).toMatch(/^data:image\/svg\+xml;base64,/)
    expect(wrapper.findAll('svg, script, iframe')).toHaveLength(0)
  })

  it('rejects a content type outside the image allowlist', async () => {
    readImageBlob.mockResolvedValue({ status: 'ok', data: { kind: 'ready', mimeType: 'text/html', bytes: svg, size: svg.length } })
    const diff = file(null, { ...after, bytes: svg.length }, 'image.svg')
    const wrapper = render(diff, 'split')
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.findAll('img')).toHaveLength(0)
    expect(wrapper.text()).toContain('Image preview unavailable')
  })

  it('keeps the binary text message and shows byte sizes', () => {
    const diff = file(before, after, 'archive.bin')
    const wrapper = render(diff, 'split')
    const sourceSides = [diff.oldBlob, diff.newBlob].filter(side => side != null)
    expect(sourceSides.length).toBeGreaterThanOrEqual(1)
    expect(wrapper.findAll('[data-diff-binary]').length).toBeGreaterThanOrEqual(1)
    expect(wrapper.text()).toContain('8 B → 8 B')
    expect(wrapper.findAll('img')).toHaveLength(0)
  })
})
