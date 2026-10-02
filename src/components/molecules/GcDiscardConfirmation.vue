<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { LINE_SELECTION_COPY } from '@/constants/lineSelection'
import { STAGING_COPY } from '@/constants/staging'
import type { DiscardConfirmation } from '@/constants/staging'

const props = defineProps<{ confirmation: DiscardConfirmation }>()
const emit = defineEmits<{ cancel: []; confirm: [] }>()
const title = props.confirmation.lines.kind === 'lines' ? LINE_SELECTION_COPY.discard : STAGING_COPY.discard
</script>

<template>
  <GcModal open role="alertdialog" :title="title" @close="emit('cancel')">
    <p class="text-gc-13 text-tx">{{ confirmation.path }} — {{ confirmation.header }}</p>
    <p v-if="confirmation.lines.kind === 'lines'" class="text-gc-13 text-tx">{{ confirmation.lines.lineIndices.length }} {{ LINE_SELECTION_COPY.selected }}</p>
    <p class="text-gc-13 text-red">{{ STAGING_COPY.warning }}</p>
    <div class="flex gap-gc-8">
      <GcButton autofocus variant="primary" data-cancel-discard @click="emit('cancel')">{{ STAGING_COPY.cancel }}</GcButton>
      <GcButton data-confirm-discard @click="emit('confirm')">{{ confirmation.lines.kind === 'lines' ? LINE_SELECTION_COPY.confirm : STAGING_COPY.confirm }}</GcButton>
    </div>
  </GcModal>
</template>
