<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import { ref } from 'vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { FILE_SEARCH_COPY as copy } from '@/constants/fileSearch'

const query = defineModel<string>({ required: true })
defineProps<{ matched: number; total: number }>()
const input = ref<InstanceType<typeof GcSearchInput> | null>(null)
function clear(): void { query.value = ''; input.value?.focus() }
</script>

<template>
  <GcToolbar class="file-search" :label="copy.label" density="compact" bordered>
    <template #start>
      <GcSearchInput ref="input" v-model="query" class="flex-1" data-file-search :label="copy.label" :placeholder="copy.placeholder" :title="copy.hint" autocomplete="off" spellcheck="false" @keydown.esc.stop.prevent="clear" />
      <GcButton size="iconSmall" variant="mutedIcon" v-if="query" type="button" :aria-label="copy.clear" :title="copy.clear" @click="clear"><GcIcon name="x" aria-hidden="true" /></GcButton>
    </template>
    <template #end><GcCountBadge v-if="query.trim()" role="status" :count="copy.count(matched, total)" /></template>
  </GcToolbar>
</template>

<style scoped>
.file-search { background: var(--gc-panel); }
</style>
