<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import { LINE_SELECTION_COPY } from '@/constants/lineSelection'
import { STAGING_COPY } from '@/constants/staging'
import type { DiscardConfirmation } from '@/constants/staging'

defineProps<{ confirmation: DiscardConfirmation }>()
const emit = defineEmits<{ cancel: []; confirm: [] }>()
</script>

<template>
  <GcCard role="alertdialog" :aria-label="confirmation.lines.kind === 'lines' ? LINE_SELECTION_COPY.discard : STAGING_COPY.discard" class="p-gc-12" @keydown.esc="emit('cancel')">
    <p class="text-gc-13 text-tx">{{ confirmation.path }} — {{ confirmation.header }}</p>
    <p v-if="confirmation.lines.kind === 'lines'" class="text-gc-13 text-tx">{{ confirmation.lines.lineIndices.length }} {{ LINE_SELECTION_COPY.selected }}</p>
    <p class="text-gc-13 text-red">{{ STAGING_COPY.warning }}</p>
    <div class="flex gap-gc-8">
      <GcButton autofocus variant="primary" data-cancel-discard @click="emit('cancel')">{{ STAGING_COPY.cancel }}</GcButton>
      <GcButton data-confirm-discard @click="emit('confirm')">{{ confirmation.lines.kind === 'lines' ? LINE_SELECTION_COPY.confirm : STAGING_COPY.confirm }}</GcButton>
    </div>
  </GcCard>
</template>
