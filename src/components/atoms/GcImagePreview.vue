<script setup lang="ts">
import { IMAGE_DIFF_COPY } from '@/constants/imageDiff'

defineProps<{ src: string; side: 'before' | 'after' }>()
const emit = defineEmits<{ dimensions: [width: number, height: number]; failed: [] }>()

function loaded(event: Event): void {
  if (!(event.target instanceof HTMLImageElement)) return
  emit('dimensions', event.target.naturalWidth, event.target.naturalHeight)
}
</script>

<template>
  <img :src="src" :alt="side === 'before' ? IMAGE_DIFF_COPY.before : IMAGE_DIFF_COPY.after"
    :data-image-side="side" class="block h-full w-full object-contain"
    @load="loaded" @error="emit('failed')" />
</template>
