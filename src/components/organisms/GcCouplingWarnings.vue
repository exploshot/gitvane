<script setup lang="ts">
import { computed, onBeforeUnmount, useId, watch } from 'vue'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { COUPLING_COPY } from '@/constants/repositoryCoupling'
import { useRepositoryCouplingStore } from '@/stores/repositoryCoupling'

const props = defineProps<{ repoPath: string | null; paths: string[]; context: 'review' | 'commit' }>()
const store = useRepositoryCouplingStore()
const instanceId = useId()
const key = computed(() => props.repoPath === null || props.paths.length === 0 ? null
  : JSON.stringify([instanceId, props.repoPath, props.paths, props.context]))
const state = computed(() => key.value === null ? null : store.records[key.value] ?? null)
const selectionLimit = computed(() => state.value?.selectionLimit ?? null)
useStoreStatusTask({ kind: 'component-progress', active: () => state.value?.status === 'loading',
  repoPath: () => props.repoPath, subject: () => COUPLING_COPY.working,
  failure: () => state.value?.failure ?? null, publishMessage: false })

watch(key, (current, previous) => {
  if (previous !== null && previous !== undefined) store.cancel(previous)
  if (current !== null && props.repoPath !== null) void store.load(current, props.repoPath, [...props.paths], props.context)
}, { immediate: true })
onBeforeUnmount(() => { if (key.value !== null) store.cancel(key.value) })
</script>

<template>
  <p v-if="selectionLimit !== null" class="p-gc-12 text-tx3" role="status" data-ui="coupling-selection-unavailable">
    {{ COUPLING_COPY.selectionLimit(selectionLimit.selected, selectionLimit.limit) }}
  </p>
  <slot />
</template>
