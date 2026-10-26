<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import GcImagePreview from '@/components/atoms/GcImagePreview.vue'
import GcImageSwipe from '@/components/atoms/GcImageSwipe.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { DIFF_COPY } from '@/constants/diff'
import { IMAGE_BASE64_CHUNK_BYTES, IMAGE_DIFF_COPY, IMAGE_MIME_TYPES, IMAGE_PREVIEW_MAX_BYTES,
  IMAGE_SWIPE_START_PERCENT, isPreviewableImageDiff } from '@/constants/imageDiff'
import type { ImageReadSource } from '@/constants/imageDiff'
import type { DiffBlob, DiffFile, ImageBlobRead, IpcError, Result } from '@/types/generated/bindings'

const props = defineProps<{ file: DiffFile; source: ImageReadSource | null; layout: 'split' | 'unified';
  readBlob: (source: ImageReadSource, oid: string, side: 'before' | 'after') => Promise<Result<ImageBlobRead, IpcError>>; binaryMessage?: string }>()
const emit = defineEmits<{ unsupported: []; refresh: [] }>()
const copy = IMAGE_DIFF_COPY
const image = computed(() => isPreviewableImageDiff(props.file))
const swipe = ref(IMAGE_SWIPE_START_PERCENT)
type Side = 'before' | 'after'
type Preview = { blob: DiffBlob | null; read: ImageBlobRead | null; src: string | null;
  loading: boolean; failed: boolean; width: number | null; height: number | null }
const sides = reactive<Record<Side, Preview>>({
  before: { blob: null, read: null, src: null, loading: false, failed: false, width: null, height: null },
  after: { blob: null, read: null, src: null, loading: false, failed: false, width: null, height: null },
})
const activeSides = computed(() => (['before', 'after'] as const).filter(side => sides[side].blob !== null))
const binaryFallback = computed(() => image.value && props.file.binary && activeSides.value.length > 0
  && activeSides.value.every(side => {
    const preview = sides[side]
    return !preview.loading && (preview.read?.kind === 'unsupported'
      || preview.read?.kind === 'ready' && (preview.src === null || preview.failed))
  }))
let generation = 0

function reportUnsupported(): void {
  if (props.file.hunks.length === 0) return
  if (activeSides.value.length === 0) { emit('unsupported'); return }
  if (activeSides.value.every(side => {
    const preview = sides[side]
    return !preview.loading && preview.blob !== null && preview.blob.bytes <= IMAGE_PREVIEW_MAX_BYTES
      && (preview.read?.kind === 'unsupported' || preview.read?.kind === 'ready' && (preview.src === null || preview.failed)
        || preview.failed || props.source === null || preview.blob.oid === null)
  })) emit('unsupported')
}

function imageFailed(side: Side): void {
  sides[side].failed = true
  reportUnsupported()
}

function dataUrl(read: Extract<ImageBlobRead, { kind: 'ready' }>): string | null {
  if (!IMAGE_MIME_TYPES.has(read.mimeType) || read.size > IMAGE_PREVIEW_MAX_BYTES
    || read.bytes.length !== read.size || !read.bytes.every(byte => Number.isInteger(byte) && byte >= 0 && byte <= 255)) return null
  let base64 = ''
  for (let offset = 0; offset < read.bytes.length; offset += IMAGE_BASE64_CHUNK_BYTES) {
    base64 += btoa(String.fromCharCode(...read.bytes.slice(offset, offset + IMAGE_BASE64_CHUNK_BYTES)))
  }
  return `data:${read.mimeType};base64,${base64}`
}

async function load(side: Side, blob: DiffBlob | null, source: ImageReadSource | null, current: number): Promise<void> {
  if (blob === null || source === null || blob.oid === null || blob.bytes > IMAGE_PREVIEW_MAX_BYTES) return
  sides[side].loading = true
  try {
    const result = await props.readBlob(source, blob.oid, side)
    if (current !== generation) return
    if (result.status !== 'ok') {
      sides[side].failed = true
      return
    }
    sides[side].read = result.data
    if (result.data.kind === 'ready') sides[side].src = dataUrl(result.data)
  } catch {
    if (current === generation) sides[side].failed = true
  } finally {
    if (current === generation) {
      sides[side].loading = false
      reportUnsupported()
    }
  }
}

watch([() => props.file, () => props.source], ([file, source]) => {
  const current = ++generation
  for (const side of ['before', 'after'] as const) {
    const preview = sides[side]
    preview.blob = side === 'before' ? file.oldBlob ?? null : file.newBlob ?? null
    preview.read = null
    preview.src = null
    preview.loading = false
    preview.failed = false
    preview.width = null
    preview.height = null
    if (image.value) void load(side, preview.blob, source, current)
  }
  if (image.value) reportUnsupported()
}, { immediate: true })

const both = computed(() => sides.before.blob !== null && sides.after.blob !== null)
const sizeDelta = computed(() => (sides.after.blob?.bytes ?? 0) - (sides.before.blob?.bytes ?? 0))
const dimensionDelta = computed(() => {
  if (activeSides.value.length === 0) return null
  if (sides.before.blob !== null && (sides.before.width === null || sides.before.height === null)
    || sides.after.blob !== null && (sides.after.width === null || sides.after.height === null)) return null
  return copy.dimensionChange((sides.after.width ?? 0) - (sides.before.width ?? 0),
    (sides.after.height ?? 0) - (sides.before.height ?? 0))
})

function sideMessage(side: Side): string {
  const preview = sides[side]
  if (preview.loading) return copy.loading
  if (preview.blob !== null && (preview.blob.bytes > IMAGE_PREVIEW_MAX_BYTES || preview.read?.kind === 'tooLarge')) return copy.tooLarge
  if (preview.read?.kind === 'unsupported') return copy.unsupported
  if (preview.read?.kind === 'stale') return copy.stale
  return copy.unavailable
}

function dimensions(side: Side, width: number, height: number): void {
  sides[side].width = width
  sides[side].height = height
}

function dimensionLabel(side: Side): string {
  const { width, height } = sides[side]
  return width === null || height === null ? copy.missingValue : copy.dimensions(width, height)
}
</script>

<template>
  <section v-if="image && !binaryFallback" data-image-comparison class="min-w-0 p-gc-12 text-gc-12 text-tx">
    <p v-if="activeSides.length === 0">{{ copy.unavailable }}</p>
    <div v-else-if="layout === 'unified' && both" data-image-unified class="flex flex-col gap-gc-8">
      <div class="relative h-80 overflow-hidden rounded-gc-6 bg-elev">
        <GcImagePreview v-if="sides.before.src && !sides.before.failed" :src="sides.before.src" side="before" class="absolute inset-0" @dimensions="(width, height) => dimensions('before', width, height)" @failed="imageFailed('before')" />
        <div v-else class="absolute inset-0 grid place-items-center"><span>{{ sideMessage('before') }}</span><GcButton v-if="sides.before.read?.kind === 'stale'" data-image-refresh size="context" variant="muted" type="button" @click="emit('refresh')">{{ copy.refresh }}</GcButton></div>
        <div class="absolute inset-0" :style="{ clipPath: `inset(0 0 0 ${swipe}%)` }">
          <GcImagePreview v-if="sides.after.src && !sides.after.failed" :src="sides.after.src" side="after" @dimensions="(width, height) => dimensions('after', width, height)" @failed="imageFailed('after')" />
          <div v-else class="grid h-full place-items-center bg-elev"><span>{{ sideMessage('after') }}</span><GcButton v-if="sides.after.read?.kind === 'stale'" data-image-refresh size="context" variant="muted" type="button" @click="emit('refresh')">{{ copy.refresh }}</GcButton></div>
        </div>
      </div>
      <GcImageSwipe v-model="swipe" :label="copy.swipe" />
    </div>
    <div v-else data-image-split class="grid gap-gc-12" :class="both ? 'grid-cols-2' : 'grid-cols-1'">
      <div v-for="side in activeSides" :key="side" class="min-w-0">
        <div class="h-80 rounded-gc-6 bg-elev">
          <GcImagePreview v-if="sides[side].src && !sides[side].failed" :src="sides[side].src" :side="side"
            @dimensions="(width, height) => dimensions(side, width, height)" @failed="imageFailed(side)" />
          <div v-else class="grid h-full place-items-center"><span>{{ sideMessage(side) }}</span><GcButton v-if="sides[side].read?.kind === 'stale'" data-image-refresh size="context" variant="muted" type="button" @click="emit('refresh')">{{ copy.refresh }}</GcButton></div>
        </div>
      </div>
    </div>
    <div class="mt-gc-8 grid gap-gc-8" :class="both ? 'grid-cols-2' : 'grid-cols-1'">
      <div v-for="side in activeSides" :key="side" :data-image-details="side">
        <strong>{{ side === 'before' ? copy.before : copy.after }}</strong>
        <span class="ml-gc-8">{{ dimensionLabel(side) }}</span>
        <span class="ml-gc-8">{{ copy.bytes(sides[side].blob?.bytes ?? 0) }}</span>
      </div>
    </div>
    <p class="mt-gc-8 text-tx3">{{ copy.sizeChange(sizeDelta) }}<span v-if="dimensionDelta" class="ml-gc-8">{{ dimensionDelta }}</span></p>
  </section>
  <p v-else data-diff-binary class="gc-empty-state--inline p-gc-12 text-gc-13 text-tx3">
    {{ binaryMessage ?? DIFF_COPY.binary }}<template v-if="file.oldBlob || file.newBlob"> {{ copy.binarySizes(file.oldBlob?.bytes ?? null, file.newBlob?.bytes ?? null) }} {{ copy.sizeChange(sizeDelta) }}</template>
  </p>
</template>
