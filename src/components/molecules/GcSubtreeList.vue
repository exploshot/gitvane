<script setup lang="ts">
import { reactive, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { SUBMODULE_COPY as copy, SUBTREE_DEFAULT_REF } from '@/constants/submodules'
import { validateSubtreeRemoteUrl } from '@/composables/useSubmodules'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import type { IpcError, SubtreeEntry } from '@/types/generated/bindings'

const props = defineProps<{
  namespace: string
  subtrees: SubtreeEntry[]
  subtreeState: SubmoduleLoadState
  subtreeError: IpcError | null
  isPullPending: (prefix: string) => boolean
  actionError: IpcError | null
  repoPath?: string | null
}>()
const emit = defineEmits<{ pull: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean] }>()

const remoteUrlByPrefix = reactive<Record<string, string>>({})
const refByPrefix = reactive<Record<string, string>>({})
const squashByPrefix = reactive<Record<string, boolean>>({})
const pullValidationErrorByPrefix = reactive<Record<string, string | null>>({})

// see NGG-193: reset per-prefix state when the repository changes
watch(() => props.repoPath, () => {
  for (const perPrefix of [remoteUrlByPrefix, refByPrefix, squashByPrefix, pullValidationErrorByPrefix]) {
    for (const key of Object.keys(perPrefix)) delete perPrefix[key]
  }
})

watch(() => props.subtrees, list => {
  for (const subtree of list) {
    if (subtree.prefix in remoteUrlByPrefix) continue
    const hint = subtree.remoteHint
    if (hint !== null && validateSubtreeRemoteUrl(hint) === null) remoteUrlByPrefix[subtree.prefix] = hint
  }
}, { immediate: true })

function refFor(prefix: string): string {
  return refByPrefix[prefix] ?? SUBTREE_DEFAULT_REF
}

function squashFor(prefix: string): boolean {
  return squashByPrefix[prefix] ?? false
}

function pull(subtree: SubtreeEntry): void {
  if (props.isPullPending(subtree.prefix)) return
  const remoteUrl = remoteUrlByPrefix[subtree.prefix] ?? ''
  const validation = validateSubtreeRemoteUrl(remoteUrl)
  pullValidationErrorByPrefix[subtree.prefix] = validation
  if (validation !== null) return
  emit('pull', subtree.prefix, remoteUrl, refFor(subtree.prefix), squashFor(subtree.prefix))
}
</script>

<template>
  <p v-if="subtreeState === 'loading' || subtreeState === 'idle'" role="status" :data-ui="`${namespace}.subtrees-loading`" class="text-tx3">{{ copy.subtreesLoading }}</p>
  <template v-else>
    <p v-if="subtreeError" role="alert" :data-ui="`${namespace}.subtree-error`" class="break-words text-red">{{ subtreeError.message }}</p>
    <p v-else-if="subtrees.length === 0" :data-ui="`${namespace}.subtrees-empty`" class="text-tx3">{{ copy.subtreesEmpty }}</p>
    <template v-else>
      <p v-if="actionError" role="alert" :data-ui="`${namespace}.subtree-action-error`" class="break-words text-red">{{ actionError.message }}</p>
      <ul>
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
          <div class="flex flex-wrap items-center gap-gc-4">
            <label :data-ui="`${namespace}.subtree-pull-remote-label`" class="text-tx3">
              {{ copy.subtreePullRemoteLabel }}
              <input
                v-model="remoteUrlByPrefix[subtree.prefix]"
                type="text"
                :disabled="isPullPending(subtree.prefix)"
                :data-ui="`${namespace}.subtree-pull-remote`"
              >
            </label>
            <label :data-ui="`${namespace}.subtree-pull-ref-label`" class="text-tx3">
              {{ copy.subtreePullRefLabel }}
              <input
                v-model="refByPrefix[subtree.prefix]"
                type="text"
                :placeholder="SUBTREE_DEFAULT_REF"
                :disabled="isPullPending(subtree.prefix)"
                :data-ui="`${namespace}.subtree-pull-ref`"
              >
            </label>
            <label :data-ui="`${namespace}.subtree-pull-squash-label`" class="text-tx3">
              <input
                v-model="squashByPrefix[subtree.prefix]"
                type="checkbox"
                :disabled="isPullPending(subtree.prefix)"
                :data-ui="`${namespace}.subtree-pull-squash`"
              >
              {{ copy.subtreePullSquashLabel }}
            </label>
            <GcButton
              :disabled="isPullPending(subtree.prefix)"
              :data-ui="`${namespace}.subtree-pull-action`"
              @click="pull(subtree)"
            >{{ copy.subtreePull }}</GcButton>
          </div>
          <p v-if="pullValidationErrorByPrefix[subtree.prefix]" role="alert" :data-ui="`${namespace}.subtree-pull-validation-error`" class="break-words text-red">{{ pullValidationErrorByPrefix[subtree.prefix] }}</p>
        </li>
      </ul>
    </template>
  </template>
</template>

<style scoped>
.overflow-wrap-anywhere { overflow-wrap: anywhere; }
</style>
