<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { NAVIGATION_COPY, NAVIGATION_HISTORY_BUTTON_CLASSES } from '@/constants/shell'

defineProps<{ canGoBack: boolean; canGoForward: boolean }>()
const emit = defineEmits<{ back: []; forward: [] }>()
</script>

<template>
  <div class="flex shrink-0 items-center gap-gc-2">
    <GcButton unstyled
      type="button"
      data-ui="navigation-history.back"
      :aria-label="NAVIGATION_COPY.back"
      :title="NAVIGATION_COPY.back"
      :disabled="!canGoBack"
      :class="NAVIGATION_HISTORY_BUTTON_CLASSES"
      @click="emit('back')"
    >
      <GcIcon name="chevron" size="control" class="rotate-90" />
    </GcButton>
    <GcButton unstyled
      type="button"
      data-ui="navigation-history.forward"
      :aria-label="NAVIGATION_COPY.forward"
      :title="NAVIGATION_COPY.forward"
      :disabled="!canGoForward"
      :class="NAVIGATION_HISTORY_BUTTON_CLASSES"
      @click="emit('forward')"
    >
      <GcIcon name="chevron" size="control" class="-rotate-90" />
    </GcButton>
  </div>
</template>
