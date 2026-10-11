<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { ref } from 'vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { FILE_SEARCH_COPY as copy } from '@/constants/fileSearch'

const query = defineModel<string>({ required: true })
defineProps<{ matched: number; total: number }>()
const input = ref<InstanceType<typeof GcTextInput> | null>(null)
function clear(): void { query.value = ''; input.value?.focus() }
</script>

<template>
  <div class="file-search">
    <div class="file-search-field">
      <GcIcon name="search" size="control" />
      <GcTextInput ref="input" v-model="query" type="search" data-file-search :aria-label="copy.label" :placeholder="copy.placeholder" :title="copy.hint" autocomplete="off" spellcheck="false" @keydown.esc.stop.prevent="clear" />
      <GcButton unstyled v-if="query" type="button" :aria-label="copy.clear" :title="copy.clear" @click="clear"><GcIcon name="x" aria-hidden="true" /></GcButton>
    </div>
    <span v-if="query.trim()" role="status" class="file-search-count">{{ copy.count(matched, total) }}</span>
  </div>
</template>

<style scoped>
.file-search { flex: none; padding: var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-panel); }
.file-search-field { display: flex; align-items: center; gap: var(--gc-size-6); padding: var(--gc-size-4) var(--gc-size-6); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-3); background: var(--gc-elev); color: var(--gc-tx2); }
.file-search-field:focus-within { border-color: var(--gc-ac); }
input { min-width: 0; width: 100%; background: transparent; font-size: var(--gc-size-12); outline: none; }
input::-webkit-search-cancel-button { display: none; }
button { flex: none; padding: 0 var(--gc-size-4); }
.file-search-count { display: block; padding-top: var(--gc-size-4); color: var(--gc-tx3); font-size: var(--gc-size-11); }
</style>
