<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { PREVIEW_COPY as copy } from '@/constants/preview'

defineProps<{ tabId: string; savingDraft: boolean; configured: boolean; editor: string;
  unsavedDraft: boolean; exportText: string | null; repositoryPath: string | null }>()
const emit = defineEmits<{ 'update:editor': [value: string]; save: []; export: [] }>()
</script>

<template>
  <div class="preview-draft">
    <GcFormField :label="copy.draft">
      <GcTextarea :id="`preview-draft-${tabId}`" :model-value="editor" data-ui="preview.draft" spellcheck="false" @update:model-value="emit('update:editor', $event)" />
    </GcFormField>
    <p v-if="unsavedDraft">{{ copy.unsavedDraft }}</p>
    <GcButton data-ui="preview.save-draft" :disabled="savingDraft" @click="emit('save')">{{ copy.saveDraft }}</GcButton>
    <GcButton data-ui="preview.export-draft" :disabled="!configured || unsavedDraft || repositoryPath === null" @click="emit('export')">{{ copy.exportDraft }}</GcButton>
    <p v-if="exportText !== null">{{ copy.exported }}</p>
    <GcTextarea v-if="exportText !== null" :aria-label="copy.exportName" :value="exportText" readonly />
  </div>
</template>

<style scoped>
.preview-draft { display: grid; gap: var(--gc-size-8); padding: var(--gc-size-8); border-bottom: 1px solid var(--gc-bd); }
.preview-draft textarea { width: 100%; min-height: var(--gc-size-96); resize: vertical; }
</style>
