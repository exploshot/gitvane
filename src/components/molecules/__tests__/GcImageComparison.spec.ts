import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcImageComparison from '@/components/organisms/GcImageComparisonLoader.vue'
import { IMAGE_PREVIEW_MAX_BYTES, isImagePath } from '@/constants/imageDiff'
import { useSettingsStore } from '@/stores/settings'
import type { DiffFile } from '@/types/generated/bindings'

const { readImageBlob, readWorkingImage, readReviewImageBlob } = vi.hoisted(() => ({
  readImageBlob: vi.fn(), readWorkingImage: vi.fn(), readReviewImageBlob: vi.fn(),
}))
vi.mock('@/api/ipcCommands', () => ({
  commands: { readImageBlob, readWorkingImage, readReviewImageBlob },
}))
enableAutoUnmount(afterEach)

const png = [137, 80, 78, 71, 13, 10, 26, 10]
const changedPng = [...png, 1, 2, 3, 4]
const svg = Array.from(new TextEncoder().encode('<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>'))
const before = { oid: 'a'.repeat(40), bytes: png.length }
const after = { oid: 'b'.repeat(40), bytes: changedPng.length }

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
  expect(sourceSides.length).toBeGreaterThan(0)
  const comparisons = wrapper.findAll('[data-image-comparison]')
  expect(comparisons).toHaveLength(1)
  const details = wrapper.findAll('[data-image-details]')
  expect(details).toHaveLength(sourceSides.length)
}

beforeEach(() => {
  readImageBlob.mockReset()
  readWorkingImage.mockReset()
  readReviewImageBlob.mockReset()
  readImageBlob.mockImplementation(async (_repoPath: string, oid: string) => {
    const bytes = oid === before.oid ? png : changedPng
    return { status: 'ok', data: { kind: 'ready', mimeType: 'image/png', bytes, size: bytes.length } }
  })
  readReviewImageBlob.mockImplementation(async (_review: unknown, _base: string | null, _head: string, oid: string) => {
    const bytes = oid === before.oid ? png : changedPng
    return { status: 'ok', data: { kind: 'ready', mimeType: 'image/png', bytes, size: bytes.length } }
  })
  readWorkingImage.mockResolvedValue({ status: 'ok', data: {
    kind: 'ready', mimeType: 'image/png', bytes: changedPng, size: changedPng.length,
  } })
})

describe('GcImageComparison', () => {
  it('reads a working image by confined path and expected hash', async () => {
    const diff = { ...file(), newBlob: { ...after, workingPath: 'image.png' },
      context: { id: 'working-image', target: { kind: 'workdirToIndex' },
      oldPathBytes: null, newPathBytes: null, oldLineCount: 0, newLineCount: 0 } } as DiffFile
    const wrapper = render(diff, 'split')
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.findAll('img')).toHaveLength(2)
    expect(readImageBlob).toHaveBeenCalledTimes(1)
    expect(readImageBlob).toHaveBeenCalledWith('/repo', before.oid)
    expect(readWorkingImage).toHaveBeenCalledTimes(1)
    expect(readWorkingImage).toHaveBeenCalledWith('/repo', 'image.png', after.oid)
  })

  it('shows a stale placeholder with a refresh action', async () => {
    readWorkingImage.mockResolvedValue({ status: 'ok', data: { kind: 'stale' } })
    const working = { ...after, workingPath: 'image.png' }
    const diff = file(null, working)
    const wrapper = render(diff, 'split')
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.findAll('img')).toHaveLength(0)
    expect(wrapper.findAll('[data-image-stale]')).toHaveLength(1)
    expect(wrapper.text()).toContain('Image changed since this diff was computed')
    await wrapper.get('[data-image-stale]').trigger('click')
    expect(wrapper.emitted('refresh')).toHaveLength(1)
  })
  it('renders split images with both size and dimension changes', async () => {
    const diff = file()
    const wrapper = render(diff, 'split')
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.find('[data-image-split]').exists()).toBe(true)
    expect(wrapper.findAll('img')).toHaveLength(2)
    expect(wrapper.text()).toContain('Size Δ +4 B')
    for (const image of wrapper.findAll('img')) {
      const beforeSide = image.attributes('data-image-side') === 'before'
      Object.defineProperty(image.element, 'naturalWidth', { value: beforeSide ? 16 : 24 })
      Object.defineProperty(image.element, 'naturalHeight', { value: beforeSide ? 12 : 18 })
      await image.trigger('load')
    }
    expect(wrapper.text()).toContain('16 × 12 px')
    expect(wrapper.text()).toContain('24 × 18 px')
    expect(wrapper.text()).toContain('Dimensions Δ +8 × +6 px')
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

  it('shows image bytes when a format extension is renamed', async () => {
    const diff = { ...file(), oldPath: 'photo.png', newPath: 'photo.jpg' }
    const wrapper = render(diff, 'split')
    await flushPromises()
    assertPopulation(wrapper, diff)
    const images = wrapper.findAll('img')
    expect(images).toHaveLength(2)
    expect(images.every(image => image.attributes('src')?.startsWith('data:image/png;base64,'))).toBe(true)
  })

  it('previews an image whose Git path identity contains non-UTF-8 bytes', async () => {
    const identity = 'git-raw-path:696d6167652dff2e706e67'
    const diff = file(before, after, identity)
    const paths = [diff.oldPath, diff.newPath].filter(path => path !== null)
    expect(paths.length).toBeGreaterThan(0)
    expect(paths.every(isImagePath)).toBe(true)
    const wrapper = render(diff, 'split')
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.findAll('img')).toHaveLength(paths.length)
    expect(readImageBlob).toHaveBeenCalledTimes(paths.length)
  })

  it('reads managed Review images without a linked repository path', async () => {
    const review = { connectionId: 'github|review', remoteId: 'repository', fullPath: 'owner/repository', number: 7 }
    const pinia = createPinia()
    const diff = file()
    const wrapper = mount(GcImageComparison, { props: { file: diff, repoPath: null,
      review, baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) }, global: { plugins: [pinia] } })
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.findAll('img')).toHaveLength(2)
    expect(readImageBlob).not.toHaveBeenCalled()
    expect(readReviewImageBlob).toHaveBeenCalledTimes(2)
    expect(readReviewImageBlob).toHaveBeenCalledWith(review, 'a'.repeat(40), 'b'.repeat(40), before.oid)
    expect(readReviewImageBlob).toHaveBeenCalledWith(review, 'a'.repeat(40), 'b'.repeat(40), after.oid)
  })

  it('passes an absent Review base as null', async () => {
    const review = { connectionId: 'github|review', remoteId: 'repository', fullPath: 'owner/repository', number: 7 }
    const diff = file()
    const wrapper = mount(GcImageComparison, { props: { file: diff, repoPath: null,
      review, baseOid: null, headOid: 'b'.repeat(40) }, global: { plugins: [createPinia()] } })
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(readReviewImageBlob).toHaveBeenCalledTimes(2)
    expect(readReviewImageBlob).toHaveBeenCalledWith(review, null, 'b'.repeat(40), before.oid)
    expect(readReviewImageBlob).toHaveBeenCalledWith(review, null, 'b'.repeat(40), after.oid)
  })

  it('reads managed Review blobs when a linked checkout is also available', async () => {
    const review = { connectionId: 'github|review', remoteId: 'repository', fullPath: 'owner/repository', number: 7 }
    const diff = file()
    const wrapper = mount(GcImageComparison, { props: { file: diff, repoPath: '/linked',
      review, baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40),
      readSource: { kind: 'review', review, baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) } },
    global: { plugins: [createPinia()] } })
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.findAll('img')).toHaveLength(2)
    expect(readImageBlob).not.toHaveBeenCalled()
    expect(readReviewImageBlob).toHaveBeenCalledTimes(2)
  })

  it.each([
    { name: 'added', oldBlob: null, newBlob: after, side: 'after', dimensions: 'Dimensions Δ +24 × +18 px' },
    { name: 'deleted', oldBlob: before, newBlob: null, side: 'before', dimensions: 'Dimensions Δ −16 × −12 px' },
  ])('renders only the $side side of a $name image', async ({ oldBlob, newBlob, side, dimensions }) => {
    const diff = file(oldBlob, newBlob)
    const wrapper = render(diff, 'unified')
    await flushPromises()
    assertPopulation(wrapper, diff)
    expect(wrapper.findAll('img')).toHaveLength(1)
    expect(wrapper.get('img').attributes('data-image-side')).toBe(side)
    expect(wrapper.find('input[type="range"]').exists()).toBe(false)
    const image = wrapper.get('img')
    Object.defineProperty(image.element, 'naturalWidth', { value: side === 'after' ? 24 : 16 })
    Object.defineProperty(image.element, 'naturalHeight', { value: side === 'after' ? 18 : 12 })
    await image.trigger('load')
    expect(wrapper.text()).toContain(dimensions)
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

  it('rejects a content type outside the image allowlist with a binary notice', async () => {
    readImageBlob.mockResolvedValue({ status: 'ok', data: { kind: 'ready', mimeType: 'text/html', bytes: svg, size: svg.length } })
    const diff = file(null, { ...after, bytes: svg.length }, 'image.svg')
    const wrapper = render(diff, 'split')
    await flushPromises()
    expect([diff.oldBlob, diff.newBlob].filter(side => side != null).length).toBeGreaterThan(0)
    expect(wrapper.findAll('[data-diff-binary]')).toHaveLength(1)
    expect(wrapper.findAll('img')).toHaveLength(0)
    expect(wrapper.text()).toContain('Binary file — text diff unavailable.')
    expect(wrapper.text()).toContain(`— → ${svg.length} B`)
  })

  it('shows binary sizes for unsupported bytes in an image-named binary', async () => {
    readImageBlob.mockResolvedValue({ status: 'ok', data: { kind: 'unsupported', size: png.length } })
    const diff = file()
    const wrapper = render(diff, 'split')
    await flushPromises()
    const sourceSides = [diff.oldBlob, diff.newBlob].filter(side => side != null)
    expect(sourceSides.length).toBeGreaterThan(0)
    expect(wrapper.findAll('[data-diff-binary]')).toHaveLength(1)
    expect(wrapper.text()).toContain('Binary file — text diff unavailable.')
    expect(wrapper.text()).toContain('8 B → 12 B')
    expect(wrapper.findAll('[data-image-comparison]')).toHaveLength(0)
    expect(wrapper.emitted('unsupported')).toBeUndefined()
  })

  it('requests text fallback when SVG bytes are unsupported and hunks exist', async () => {
    readImageBlob.mockResolvedValue({ status: 'ok', data: { kind: 'unsupported', size: svg.length } })
    const diff = { ...file(null, { ...after, bytes: svg.length }, 'image.svg'), binary: false,
      hunks: [{ header: '@@ -1 +1 @@', oldStart: 1, oldLines: 1, newStart: 1, newLines: 1,
        selection: null, lines: [] }] } as DiffFile
    const wrapper = render(diff, 'split')
    await flushPromises()
    expect(diff.hunks.length).toBeGreaterThan(0)
    assertPopulation(wrapper, diff)
    expect(wrapper.emitted('unsupported')).toHaveLength(1)
  })

  it('requests text fallback when an SVG diff has hunks but no image blobs', () => {
    const diff = { ...file(null, null, 'notes.svg'), oldPath: 'notes.svg', newPath: 'notes.svg', binary: false,
      hunks: [{ header: '@@ -1 +1 @@', oldStart: 1, oldLines: 1, newStart: 1, newLines: 1,
        selection: null, lines: [] }] } as DiffFile
    const wrapper = render(diff, 'split')
    expect(diff.hunks.length).toBeGreaterThan(0)
    expect(wrapper.emitted('unsupported')).toHaveLength(1)
    expect(readImageBlob).not.toHaveBeenCalled()
  })

  it('keeps the binary text message and shows byte sizes', () => {
    const diff = file(before, after, 'archive.bin')
    const wrapper = render(diff, 'split')
    const sourceSides = [diff.oldBlob, diff.newBlob].filter(side => side != null)
    expect(sourceSides.length).toBeGreaterThan(0)
    expect(wrapper.findAll('[data-diff-binary]')).toHaveLength(1)
    expect(wrapper.text()).toContain('8 B → 12 B')
    expect(wrapper.findAll('img')).toHaveLength(0)
  })

  it.each(['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'ico', 'svg'])
  ('previews a valid %s image even when Git supplies text hunks', async extension => {
    const diff = { ...file(before, after, `image.${extension}`), binary: false,
      hunks: [{ header: '@@ -1 +1 @@', oldStart: 1, oldLines: 1,
        newStart: 1, newLines: 1, selection: null, lines: [] }] } as DiffFile
    const wrapper = render(diff, 'split')
    await flushPromises()
    expect(diff.hunks.length).toBeGreaterThan(0)
    assertPopulation(wrapper, diff)
    expect(wrapper.findAll('img')).toHaveLength(2)
    expect(wrapper.emitted('unsupported')).toBeUndefined()
  })

  it('requests text fallback for unsupported bytes in a png diff with hunks', async () => {
    readImageBlob.mockResolvedValue({ status: 'ok', data: { kind: 'unsupported', size: png.length } })
    const diff = { ...file(), binary: false, hunks: [{ header: '@@ -1 +1 @@', oldStart: 1, oldLines: 1,
      newStart: 1, newLines: 1, selection: null, lines: [] }] } as DiffFile
    const wrapper = render(diff, 'split')
    await flushPromises()
    expect(diff.hunks.length).toBeGreaterThan(0)
    expect(wrapper.emitted('unsupported')).toHaveLength(1)
    expect(wrapper.findAll('img')).toHaveLength(0)
  })
})
