<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { SUBMODULE_COPY as copy } from '@/constants/submodules'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import type { IpcError, SubtreeEntry } from '@/types/generated/bindings'

defineProps<{
  namespace: string
  subtrees: SubtreeEntry[]
  subtreeState: SubmoduleLoadState
  subtreeError: IpcError | null
}>()
</script>

<template>
  <p v-if="subtreeState === 'loading' || subtreeState === 'idle'" role="status" :data-ui="`${namespace}.subtrees-loading`" class="text-tx3">{{ copy.subtreesLoading }}</p>
  <template v-else>
    <p v-if="subtreeError" role="alert" :data-ui="`${namespace}.subtree-error`" class="break-words text-red">{{ subtreeError.message }}</p>
    <p v-else-if="subtrees.length === 0" :data-ui="`${namespace}.subtrees-empty`" class="text-tx3">{{ copy.subtreesEmpty }}</p>
    <ul v-else>
      <li v-for="subtree in subtrees" :key="subtree.prefix" :data-ui="`${namespace}.subtree`" class="flex flex-col gap-gc-2 py-gc-2">
        <span :data-ui="`${namespace}.subtree-prefix`" class="overflow-wrap-anywhere text-tx">{{ subtree.prefix }}</span>
        <span class="flex flex-wrap items-center gap-gc-4 text-tx3">
          {{ copy.subtreeSplit }}:
          <GcOidToken v-if="subtree.splitCommit" :data-ui="`${namespace}.subtree-split`" :oid="subtree.splitCommit" />
          <span v-else :data-ui="`${namespace}.subtree-split-none`">{{ copy.subtreeNone }}</span>
        </span>
        <span class="flex flex-wrap items-center gap-gc-4 text-tx3">
          {{ copy.subtreeLastSync }}:
          <GcOidToken :data-ui="`${namespace}.subtree-last-sync`" :oid="subtree.lastSyncCommit" />
        </span>
      </li>
    </ul>
  </template>
</template>

<style scoped>
.overflow-wrap-anywhere { overflow-wrap: anywhere; }
</style>
