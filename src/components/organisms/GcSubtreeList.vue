<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { reactive, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { dismissOidCopyFailure, reportOidCopyFailure } from '@/composables/reportOidCopyFailure'
import { SUBMODULE_COPY as copy, SUBTREE_DEFAULT_REF } from '@/constants/submodules'
import { validateSubtreeRemoteUrl } from '@/composables/useSubmodules'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import type { IpcError, SubtreeEntry } from '@/types/generated/bindings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

const props = defineProps<{
  namespace: string
  subtrees: SubtreeEntry[]
  subtreeComplete?: boolean
  subtreeState: SubmoduleLoadState
  subtreeError: IpcError | null
  isPullPending: (prefix: string) => boolean
  repoPath?: string | null
}>()
const emit = defineEmits<{ pull: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean] }>()
const tasks = useBackgroundTasksStore()

interface SubtreeFormState {
  remoteUrl: string
  ref: string
  squash: boolean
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
      if (state.remoteUrl === '' && state.ref === SUBTREE_DEFAULT_REF && !state.squash) delete stateByPrefix[key]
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
    }
  }
}, { immediate: true })

function pull(subtree: SubtreeEntry): void {
  if (props.isPullPending(subtree.prefix)) return
  const state = stateByPrefix[subtree.prefix]
  const validation = validateSubtreeRemoteUrl(state.remoteUrl)
  if (validation !== null) {
    tasks.recordFailure({ kind: 'component-progress', repoPath: props.repoPath,
      subject: copy.subtreesHeading, identityKey: subtree.prefix }, validation, null, true)
    return
  }
  emit('pull', subtree.prefix, state.remoteUrl, state.ref, state.squash)
}
</script>

<template>
  <template v-if="subtreeState !== 'loading' && subtreeState !== 'idle'">
    <GcStatusPill v-if="subtreeComplete === false" :data-ui="`${namespace}.subtrees-incomplete`" tone="warning" :label="copy.subtreesIncompleteBadge" :title="copy.subtreesIncomplete" :aria-label="copy.subtreesIncomplete" />
    <GcEmptyState v-if="subtrees.length === 0 && subtreeComplete !== false && subtreeError === null" :data-ui="`${namespace}.subtrees-empty`" icon="folder" :line="copy.subtreesEmpty" />
    <template v-else>
      <ul>
        <li v-for="subtree in subtrees" :key="subtree.prefix" :data-ui="`${namespace}.subtree`" class="flex flex-col gap-gc-2 py-gc-2">
          <span :data-ui="`${namespace}.subtree-prefix`" class="overflow-wrap-anywhere text-tx">{{ subtree.prefix }}</span>
          <span class="flex flex-wrap items-center gap-gc-4 text-tx3">
            {{ copy.subtreeSplit }}:
            <GcOidToken @copy-error="reportOidCopyFailure" @copy-success="dismissOidCopyFailure" v-if="subtree.splitCommit" :data-ui="`${namespace}.subtree-split`" :oid="subtree.splitCommit" />
            <span v-else :data-ui="`${namespace}.subtree-split-none`">{{ copy.subtreeNone }}</span>
          </span>
          <span class="flex flex-wrap items-center gap-gc-4 text-tx3">
            {{ copy.subtreeLastSync }}:
            <GcOidToken @copy-error="reportOidCopyFailure" @copy-success="dismissOidCopyFailure" :data-ui="`${namespace}.subtree-last-sync`" :oid="subtree.lastSyncCommit" />
          </span>
          <div class="flex flex-wrap items-center gap-gc-4">
            <GcFormField :data-ui="`${namespace}.subtree-pull-remote-label`" class="text-tx3" :label="copy.subtreePullRemoteLabel">
              
              <GcTextInput
                v-model="stateByPrefix[subtree.prefix].remoteUrl"
                type="text"
                :disabled="isPullPending(subtree.prefix)"
                :data-ui="`${namespace}.subtree-pull-remote`"
              />
            </GcFormField>
            <GcFormField :data-ui="`${namespace}.subtree-pull-ref-label`" class="text-tx3" :label="copy.subtreePullRefLabel">
              
              <GcTextInput
                v-model="stateByPrefix[subtree.prefix].ref"
                type="text"
                :placeholder="SUBTREE_DEFAULT_REF"
                :disabled="isPullPending(subtree.prefix)"
                :data-ui="`${namespace}.subtree-pull-ref`"
              />
            </GcFormField>
            <GcFormField :data-ui="`${namespace}.subtree-pull-squash-label`" class="text-tx3" :label="copy.subtreePullSquashLabel" inline>
              <GcCheckbox
                v-model="stateByPrefix[subtree.prefix].squash"
                :label="copy.subtreePullSquashLabel"
                :disabled="isPullPending(subtree.prefix)"
                :data-ui="`${namespace}.subtree-pull-squash`"
              />
              
            </GcFormField>
            <GcButton
              :disabled="isPullPending(subtree.prefix)"
              :data-ui="`${namespace}.subtree-pull-action`"
              @click="pull(subtree)"
            >{{ copy.subtreePull }}</GcButton>
          </div>

        </li>
      </ul>
    </template>
  </template>
</template>

<style scoped>
.overflow-wrap-anywhere { overflow-wrap: anywhere; }
</style>
