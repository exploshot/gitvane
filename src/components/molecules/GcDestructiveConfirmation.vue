<script setup lang="ts">
import { computed, useId } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import {
  consequenceBlockerSentence,
  consequenceSections,
  DESTRUCTIVE_CONFIRMATION_COPY,
  destructiveOperationDescription,
  destructiveOperationTitle,
  LOCAL_MERGE_CONFIRMATION_COPY,
  LOCAL_DELETE_COPY,
  MAINLINE_PICKER_MINIMUM,
  REMOTE_DELETE_COPY,
} from '@/constants/destructiveConfirmation'
import type { ConfirmationOperation, MainlineCandidate } from '@/constants/destructiveConfirmation'
import type { IpcError, OperationConsequence } from '@/types/generated/bindings'
import { isSchedulerSaturated } from '@/utils/ipcError'

const props = defineProps<{
  operation: ConfirmationOperation
  consequence: OperationConsequence | null
  mainlineCandidates: readonly MainlineCandidate[]
  selectedMainlineIndex: number | null
  error: IpcError | null
  pending: boolean
}>()
const emit = defineEmits<{ cancel: []; 'update:selectedMainlineIndex': [index: number]; confirm: [] }>()

const mainlineName = `gc-destructive-mainline-${useId()}`
const title = computed(() => {
  if (props.operation.kind === 'deleteRemoteBranch') return REMOTE_DELETE_COPY.title
  if (props.operation.kind === 'deleteLocalBranch') return LOCAL_DELETE_COPY.title
  if (props.operation.kind === 'mergeLocalPullRequest') return LOCAL_MERGE_CONFIRMATION_COPY.title
  return destructiveOperationTitle(props.operation)
})
const description = computed(() => {
  if (props.operation.kind === 'deleteRemoteBranch') return REMOTE_DELETE_COPY.description(props.operation.remoteName, props.operation.branchName, props.operation.expectedRemoteOid)
  if (props.operation.kind === 'deleteLocalBranch') return LOCAL_DELETE_COPY.description(props.operation.branchName)
  if (props.operation.kind === 'mergeLocalPullRequest') return LOCAL_MERGE_CONFIRMATION_COPY.description(props.operation.strategy, props.operation.targetBranch)
  return destructiveOperationDescription(props.operation)
})
const sections = computed(() => props.consequence === null ? [] : consequenceSections(props.consequence))
const blockers = computed(() => props.consequence === null ? [] : props.consequence.blockers.map(consequenceBlockerSentence))
const truncated = computed(() => props.consequence !== null && props.consequence.truncated)
const showMainlinePicker = computed(() => props.mainlineCandidates.length >= MAINLINE_PICKER_MINIMUM)
const confirmDisabled = computed(() => props.pending || (!['deleteRemoteBranch', 'deleteLocalBranch', 'mergeLocalPullRequest'].includes(props.operation.kind) && (props.consequence === null || props.consequence.blockers.length > 0)))
</script>

<template>
  <GcModal open role="alertdialog" :title="title" @close="emit('cancel')">
    <div class="flex flex-col gap-gc-8">
      <p data-ui="destructive-confirmation.description" class="text-gc-13 text-tx">{{ description }}</p>
      <p data-ui="destructive-confirmation.warning" class="text-gc-13 text-red">{{ DESTRUCTIVE_CONFIRMATION_COPY.warning }}</p>
      <p v-if="operation.kind === 'deleteLocalBranch' && !operation.merged" data-ui="branch-action.unmerged-warning" class="text-gc-13 text-red">{{ LOCAL_DELETE_COPY.unmerged(operation.branchName) }}</p>
      <p v-if="pending" role="status" data-ui="destructive-confirmation.pending" class="text-gc-11 text-tx2">{{ DESTRUCTIVE_CONFIRMATION_COPY.pending }}</p>

      <fieldset v-if="showMainlinePicker" data-ui="destructive-confirmation.mainline" class="flex flex-col gap-gc-4">
        <legend class="text-gc-11 text-tx2">{{ DESTRUCTIVE_CONFIRMATION_COPY.mainlineLegend }}</legend>
        <label v-for="candidate in mainlineCandidates" :key="candidate.index" class="flex min-w-0 items-center gap-gc-6 text-gc-12 text-tx">
          <input
            type="radio"
            data-ui="destructive-confirmation.mainline-option"
            :name="mainlineName"
            :value="candidate.index"
            :checked="candidate.index === selectedMainlineIndex"
            @change="emit('update:selectedMainlineIndex', candidate.index)"
          >
          <span class="min-w-0 truncate font-mono">{{ DESTRUCTIVE_CONFIRMATION_COPY.mainlineOption(candidate.index, candidate.oid, candidate.summary) }}</span>
        </label>
      </fieldset>

      <section v-for="section in sections" :key="section.key" :data-ui="`destructive-confirmation.${section.key}`" class="flex flex-col gap-gc-4">
        <h3 class="text-gc-11 text-tx2">{{ section.label }}</h3>
        <ul class="flex flex-col gap-gc-2">
          <li v-for="(entry, index) in section.entries" :key="index" data-ui="destructive-confirmation.entry" class="min-w-0 truncate font-mono text-gc-11 text-tx">{{ entry }}</li>
        </ul>
      </section>

      <p v-if="truncated" data-ui="destructive-confirmation.truncated" class="text-gc-11 text-tx2">{{ DESTRUCTIVE_CONFIRMATION_COPY.truncated }}</p>

      <section v-if="blockers.length > 0" data-ui="destructive-confirmation.blockers" class="flex flex-col gap-gc-4">
        <h3 class="text-gc-13 text-red">{{ DESTRUCTIVE_CONFIRMATION_COPY.blockersHeading }}</h3>
        <ul class="flex flex-col gap-gc-2">
          <li v-for="(blocker, index) in blockers" :key="index" data-ui="destructive-confirmation.blocker" class="text-gc-11 text-tx">{{ blocker }}</li>
        </ul>
      </section>

      <p v-if="error !== null && !isSchedulerSaturated(error)" role="alert" data-ui="destructive-confirmation.error" class="text-gc-13 text-red">{{ error.message }}</p>

      <div class="flex gap-gc-8">
        <GcButton autofocus variant="primary" data-ui="destructive-confirmation.cancel" @click="emit('cancel')">{{ DESTRUCTIVE_CONFIRMATION_COPY.cancel }}</GcButton>
        <GcButton :disabled="confirmDisabled" data-ui="destructive-confirmation.confirm" @click="emit('confirm')">{{ DESTRUCTIVE_CONFIRMATION_COPY.confirm }}</GcButton>
      </div>
    </div>
  </GcModal>
</template>
