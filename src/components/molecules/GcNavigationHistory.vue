<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { NAVIGATION_COPY } from '@/constants/shell'

defineProps<{ canGoBack: boolean; canGoForward: boolean }>()
const emit = defineEmits<{ back: []; forward: [] }>()
</script>

<template>
  <div class="flex shrink-0 items-center gap-gc-2">
    <GcButton size="icon" variant="icon"
      type="button"
      data-ui="navigation-history.back"
      :aria-label="NAVIGATION_COPY.back"
      :title="NAVIGATION_COPY.back"
      :disabled="!canGoBack"
      @click="emit('back')"
    >
      <GcIcon name="chevron" size="control" class="rotate-90" />
    </GcButton>
    <GcButton size="icon" variant="icon"
      type="button"
      data-ui="navigation-history.forward"
      :aria-label="NAVIGATION_COPY.forward"
      :title="NAVIGATION_COPY.forward"
      :disabled="!canGoForward"
      @click="emit('forward')"
    >
      <GcIcon name="chevron" size="control" class="-rotate-90" />
    </GcButton>
  </div>
</template>
