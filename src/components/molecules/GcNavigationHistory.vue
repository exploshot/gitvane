<script setup lang="ts">
import { storeToRefs } from 'pinia'

import GcIcon from '@/components/atoms/GcIcon.vue'
import { NAVIGATION_COPY, NAVIGATION_HISTORY_BUTTON_CLASSES } from '@/constants/shell'
import { useShellStore } from '@/stores/shell'

const shell = useShellStore()
const { canGoBack, canGoForward } = storeToRefs(shell)
</script>

<template>
  <div class="flex shrink-0 items-center gap-gc-2">
    <button
      type="button"
      data-ui="navigation-history.back"
      :aria-label="NAVIGATION_COPY.back"
      :title="NAVIGATION_COPY.back"
      :disabled="!canGoBack"
      :class="NAVIGATION_HISTORY_BUTTON_CLASSES"
      @click="shell.goBack()"
    >
      <GcIcon name="chevron" size="control" class="rotate-90" />
    </button>
    <button
      type="button"
      data-ui="navigation-history.forward"
      :aria-label="NAVIGATION_COPY.forward"
      :title="NAVIGATION_COPY.forward"
      :disabled="!canGoForward"
      :class="NAVIGATION_HISTORY_BUTTON_CLASSES"
      @click="shell.goForward()"
    >
      <GcIcon name="chevron" size="control" class="-rotate-90" />
    </button>
  </div>
</template>
