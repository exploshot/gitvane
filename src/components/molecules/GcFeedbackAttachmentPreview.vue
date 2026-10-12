<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import { FEEDBACK_COPY as copy } from '@/constants/feedback'
import type { FeedbackAttachment } from '@/types/generated/bindings'
import { computed } from 'vue'

const props = defineProps<{ attachment: FeedbackAttachment; logText?: string; disabled?: boolean }>()
const emit = defineEmits<{ remove: [] }>()
const imageSource = computed(() => `data:${props.attachment.contentType};base64,${props.attachment.dataBase64}`)
</script>

<template>
  <div class="flex min-w-0 flex-col gap-gc-4 rounded border border-bd p-gc-6" data-ui="feedback.attachment">
    <div class="flex min-w-0 items-center justify-between gap-gc-6">
      <span class="truncate text-gc-12">{{ attachment.fileName }}</span>
      <GcButton size="text" type="button" :disabled="disabled" :aria-label="copy.removeAttachment(attachment.fileName)" data-ui="feedback.remove" @click="emit('remove')">{{ copy.removeAttachment(attachment.fileName) }}</GcButton>
    </div>
    <template v-if="attachment.kind === 'logs'">
      <label class="text-gc-12 text-tx2">{{ copy.logPreview }}</label>
      <GcTextarea :value="logText" readonly rows="8" class="min-w-0 resize-y overflow-auto rounded border border-bd bg-panel p-gc-6 font-mono text-gc-12" data-ui="feedback.log-preview" />
    </template>
    <img v-else :src="imageSource" :alt="attachment.fileName" class="max-h-32 max-w-full self-start object-contain" data-ui="feedback.thumbnail">
  </div>
</template>
