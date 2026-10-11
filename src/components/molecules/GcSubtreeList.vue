<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { reactive, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { SUBMODULE_COPY as copy, SUBTREE_DEFAULT_REF } from '@/constants/submodules'
import { validateSubtreeRemoteUrl } from '@/composables/useSubmodules'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import type { IpcError, SubtreeEntry } from '@/types/generated/bindings'
import { useMessagesStore } from '@/stores/messages'

const props = defineProps<{
  namespace: string
  subtrees: SubtreeEntry[]
  subtreeComplete?: boolean
  subtreeState: SubmoduleLoadState
  subtreeError: IpcError | null
  isPullPending: (prefix: string) => boolean
  actionError: IpcError | null
  repoPath?: string | null
}>()
const emit = defineEmits<{ pull: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean] }>()
const messages = useMessagesStore()
watch(() => props.actionError?.message, failure => {
  if (failure) messages.add({ key: `${props.repoPath}:${failure}`, severity: 'error', source: copy.subtreesHeading, text: failure })
}, { immediate: true })

interface SubtreeFormState {
  remoteUrl: string
  ref: string
  squash: boolean
  validationError: string | null
}

const stateByPrefix = reactive<Record<string, SubtreeFormState>>(Object.create(null) as Record<string, SubtreeFormState>)
let activeRepoPath = props.repoPath
let activeSubtrees = props.subtrees
let awaitingSubtreeRefresh = false

// see NGG-193: reset per-prefix state when the repository changes
watch([() => props.repoPath, () => props.subtrees], ([repoPath, list]) => {
  const repoChanged = activeRepoPath !== repoPath
  const listChanged = activeSubtrees !== list
  if (repoChanged) {
    for (const key of Object.keys(stateByPrefix)) delete stateByPrefix[key]
    activeRepoPath = repoPath
    awaitingSubtreeRefresh = !listChanged
  } else if (listChanged && awaitingSubtreeRefresh) {
    for (const [key, state] of Object.entries(stateByPrefix)) {
      if (state.remoteUrl === '' && state.ref === SUBTREE_DEFAULT_REF && !state.squash && state.validationError === null) delete stateByPrefix[key]
    }
    awaitingSubtreeRefresh = false
  }
  activeSubtrees = list
  for (const subtree of list) {
    if (Object.hasOwn(stateByPrefix, subtree.prefix)) continue
    const hint = subtree.remoteHint
    stateByPrefix[subtree.prefix] = {
      remoteUrl: (!repoChanged || listChanged) && hint !== null && validateSubtreeRemoteUrl(hint) === null ? hint : '',
      ref: SUBTREE_DEFAULT_REF,
      squash: false,
      validationError: null,
    }
  }
}, { immediate: true })

function pull(subtree: SubtreeEntry): void {
  if (props.isPullPending(subtree.prefix)) return
  const state = stateByPrefix[subtree.prefix]
  const validation = validateSubtreeRemoteUrl(state.remoteUrl)
  state.validationError = validation
  if (validation !== null) return
  emit('pull', subtree.prefix, state.remoteUrl, state.ref, state.squash)
}
</script>

<template>
  <template v-if="subtreeState !== 'loading' && subtreeState !== 'idle'">
    <GcMessageRelay v-if="subtreeError" :message="subtreeError.message" />
    <p v-else-if="subtrees.length === 0 && subtreeComplete !== false" :data-ui="`${namespace}.subtrees-empty`" class="text-tx3">{{ copy.subtreesEmpty }}</p>
    <template v-else>
      <p v-if="subtreeComplete === false" role="status" :data-ui="`${namespace}.subtrees-incomplete`" class="text-tx3">{{ copy.subtreesIncomplete }}</p>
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
                v-model="stateByPrefix[subtree.prefix].remoteUrl"
                type="text"
                :disabled="isPullPending(subtree.prefix)"
                :data-ui="`${namespace}.subtree-pull-remote`"
              >
            </label>
            <label :data-ui="`${namespace}.subtree-pull-ref-label`" class="text-tx3">
              {{ copy.subtreePullRefLabel }}
              <input
                v-model="stateByPrefix[subtree.prefix].ref"
                type="text"
                :placeholder="SUBTREE_DEFAULT_REF"
                :disabled="isPullPending(subtree.prefix)"
                :data-ui="`${namespace}.subtree-pull-ref`"
              >
            </label>
            <label :data-ui="`${namespace}.subtree-pull-squash-label`" class="text-tx3">
              <input
                v-model="stateByPrefix[subtree.prefix].squash"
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
          <p v-if="stateByPrefix[subtree.prefix].validationError" role="alert" :data-ui="`${namespace}.subtree-pull-validation-error`" class="break-words text-red">{{ stateByPrefix[subtree.prefix].validationError }}</p>
        </li>
      </ul>
    </template>
  </template>
</template>

<style scoped>
.overflow-wrap-anywhere { overflow-wrap: anywhere; }
</style>
