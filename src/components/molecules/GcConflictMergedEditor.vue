<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { CONFLICT_COPY, CONFLICT_LAYOUT } from '@/constants/conflict'

defineProps<{ text: string; active: boolean }>()
const emit = defineEmits<{ choose: []; update: [text: string] }>()

function relayInput(event: Event): void {
  if (!(event.target instanceof HTMLTextAreaElement)) return
  emit('update', event.target.value)
}
</script>

<template>
  <section :data-active="active" :class="CONFLICT_LAYOUT.resultPane" data-merged-editor class="flex min-w-0 flex-col overflow-hidden border-x border-bd">
    <header :class="CONFLICT_LAYOUT.paneHeader" class="flex shrink-0 items-center justify-between gap-gc-8 border-b border-bd bg-elev px-gc-10">
      <span class="truncate text-gc-11 font-semibold uppercase tracking-gc-section text-tx2">{{ CONFLICT_COPY.resultLabel }}</span>
      <span class="shrink-0 text-gc-11 text-tx3">{{ CONFLICT_COPY.editable }}</span>
      <GcButton :variant="active ? 'primary' : 'ghost'" data-choose="merged" @click="emit('choose')">{{ CONFLICT_COPY.choices.merged }}</GcButton>
    </header>
    <textarea
      :value="text"
      :aria-label="CONFLICT_COPY.resultLabel"
      spellcheck="false"
      data-merged-text
      class="min-h-0 min-w-0 flex-1 resize-none bg-bg p-gc-12 font-mono text-gc-12 leading-gc-body text-tx focus-visible:outline focus-visible:outline-ac"
      @input="relayInput"
    />
  </section>
</template>
