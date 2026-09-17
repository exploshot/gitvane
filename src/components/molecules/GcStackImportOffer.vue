<script setup lang="ts">
import { computed, ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import {
  FOREIGN_STACK_TOOL_LABELS,
  STACK_COPY,
  STACK_MEMBERSHIP_KEEP_LABELS,
  STACK_UNIMPORTABLE_REASON_LABELS,
} from '@/constants/stacks'
import { stackRefusalMessage, useStacksStore } from '@/stores/stacks'

const props = defineProps<{ repoPath: string | null }>()

const stacks = useStacksStore()
const state = computed(() => props.repoPath === null ? null : stacks.stateFor(props.repoPath))
const detection = computed(() => state.value?.importDetection ?? { kind: 'none' as const })
const showPreview = ref(false)

const importError = computed(() => {
  const error = state.value?.importError ?? null
  return error === null ? null : stackRefusalMessage(error)
})
const rollbackNotice = computed(() => {
  if (state.value?.importRollback === 'rolledBack') return STACK_COPY.importRolledBack
  if (state.value?.importRollback === 'rollbackFailed') return STACK_COPY.importRollbackFailed
  return null
})

function openPreview(): void {
  showPreview.value = true
}

async function confirm(): Promise<void> {
  const current = detection.value
  const repoPath = props.repoPath
  if (repoPath === null || current.kind !== 'importable') return
  const imported = await stacks.confirmImport(repoPath, current.preview, current.tool)
  if (imported) showPreview.value = false
}

function dismiss(): void {
  if (props.repoPath !== null) stacks.dismissImportOffer(props.repoPath)
}

function dismissHandoff(): void {
  if (props.repoPath !== null) stacks.dismissHandoffNotice(props.repoPath)
}
</script>

<template>
  <div v-if="state?.showHandoffNotice === true" role="status" data-ui="stacks.import-handoff" class="flex items-center gap-gc-8 border-b border-bd bg-passed px-gc-12 py-gc-8">
    <p class="min-w-0 flex-1 text-gc-12_5 text-tx">{{ STACK_COPY.importHandoff(state.handoffTool !== null ? FOREIGN_STACK_TOOL_LABELS[state.handoffTool] : '') }}</p>
    <GcButton data-stack-dismiss-handoff @click="dismissHandoff">{{ STACK_COPY.importOfferDismiss }}</GcButton>
  </div>

  <div v-else-if="detection.kind === 'unsupportedVersion'" role="status" data-ui="stacks.import-unsupported" class="flex items-center gap-gc-8 border-b border-bd bg-panel px-gc-12 py-gc-8">
    <p class="min-w-0 flex-1 text-gc-12_5 text-tx2">{{ STACK_COPY.importUnsupportedVersion(FOREIGN_STACK_TOOL_LABELS[detection.tool]) }}</p>
    <GcButton data-stack-dismiss-import @click="dismiss">{{ STACK_COPY.importOfferDismiss }}</GcButton>
  </div>

  <div v-else-if="detection.kind === 'busy'" role="status" data-ui="stacks.import-busy" class="flex items-center gap-gc-8 border-b border-bd bg-panel px-gc-12 py-gc-8">
    <p class="min-w-0 flex-1 text-gc-12_5 text-tx2">{{ STACK_COPY.importBusy(FOREIGN_STACK_TOOL_LABELS[detection.tool]) }}</p>
    <GcButton data-stack-dismiss-import @click="dismiss">{{ STACK_COPY.importOfferDismiss }}</GcButton>
  </div>

  <div v-else-if="detection.kind === 'nothingImportable'" role="status" data-ui="stacks.import-nothing" class="flex items-center gap-gc-8 border-b border-bd bg-panel px-gc-12 py-gc-8">
    <p class="min-w-0 flex-1 text-gc-12_5 text-tx2">{{ STACK_COPY.importNothingImportable(FOREIGN_STACK_TOOL_LABELS[detection.tool]) }}</p>
    <GcButton data-stack-dismiss-import @click="dismiss">{{ STACK_COPY.importOfferDismiss }}</GcButton>
  </div>

  <div v-else-if="detection.kind === 'importable'" data-ui="stacks.import-offer" class="flex flex-col gap-gc-8 border-b border-bd bg-panel px-gc-12 py-gc-8">
    <p v-if="state?.importReoffered === true" role="status" data-stack-import-reoffer class="text-gc-11_5 text-tx3">{{ STACK_COPY.reimportOffer }}</p>
    <div v-if="!showPreview" role="status" class="flex items-center gap-gc-8">
      <p class="min-w-0 flex-1 text-gc-12_5 text-tx">{{ STACK_COPY.importOfferHeading(FOREIGN_STACK_TOOL_LABELS[detection.tool]) }}</p>
      <GcButton data-stack-open-import-preview variant="primary" @click="openPreview">{{ STACK_COPY.importOfferAction }}</GcButton>
      <GcButton data-stack-dismiss-import @click="dismiss">{{ STACK_COPY.importOfferDismiss }}</GcButton>
    </div>
    <section v-else data-ui="stacks.import-preview" :aria-label="STACK_COPY.importPreviewHeading" class="flex flex-col gap-gc-8">
      <GcSectionLabel :label="STACK_COPY.importPreviewHeading" />
      <p data-stack-import-stack-count class="text-gc-12_5 text-tx2">{{ STACK_COPY.importPreviewStacks(detection.preview.stacks.length) }}</p>

      <template v-if="detection.preview.unimportable.length > 0">
        <p data-stack-import-unimportable-count class="text-gc-12_5 text-tx2">
          {{ STACK_COPY.importPreviewUnimportable(detection.preview.unimportable.length) }}
        </p>
        <ul class="flex flex-col gap-gc-4">
          <li
            v-for="item in detection.preview.unimportable" :key="item.branchName"
            :data-stack-import-unimportable="item.branchName" class="text-gc-12 text-tx3"
          >
            {{ item.branchName }} — {{ STACK_UNIMPORTABLE_REASON_LABELS[item.reason] }}
          </li>
        </ul>
      </template>

      <template v-if="detection.preview.bindingHints.length > 0">
        <p data-stack-import-binding-hint-count class="text-gc-12_5 text-tx2">
          {{ STACK_COPY.importPreviewBindingHints(detection.preview.bindingHints.length) }}
        </p>
        <ul class="flex flex-col gap-gc-4">
          <li
            v-for="hint in detection.preview.bindingHints" :key="hint.branchName"
            :data-stack-import-binding-hint="hint.branchName" class="font-mono text-gc-12 text-tx3"
          >
            {{ STACK_COPY.importPreviewBindingHint(hint.branchName, hint.changeRequestNumber) }}
          </li>
        </ul>
      </template>

      <p v-if="detection.preview.frozenBranches.length > 0" data-stack-import-frozen-count class="text-gc-12_5 text-tx2">
        {{ STACK_COPY.importPreviewFrozen(detection.preview.frozenBranches.length) }}
      </p>

      <template v-if="detection.preview.membershipChoices.length > 0">
        <p data-stack-import-membership-note class="text-gc-12_5 text-tx2">{{ STACK_COPY.importPreviewMembershipChoice }}</p>
        <ul class="flex flex-col gap-gc-4">
          <li
            v-for="choice in detection.preview.membershipChoices" :key="choice.branchName"
            :data-stack-import-membership="choice.branchName" class="text-gc-12 text-tx3"
          >
            {{ choice.branchName }} — {{ STACK_MEMBERSHIP_KEEP_LABELS[choice.keep] }}
          </li>
        </ul>
      </template>

      <div class="flex gap-gc-8">
        <GcButton data-stack-confirm-import variant="primary" :disabled="state?.importBusy === true" @click="confirm">
          {{ state?.importBusy === true ? STACK_COPY.importing : STACK_COPY.importConfirm }}
        </GcButton>
        <GcButton data-stack-cancel-import-preview @click="showPreview = false">{{ STACK_COPY.importOfferDismiss }}</GcButton>
      </div>
      <p v-if="importError !== null" role="alert" data-stack-import-error class="text-gc-12 text-red">
        {{ STACK_COPY.importFailed }} {{ importError }}
      </p>
      <p v-if="rollbackNotice !== null" role="alert" data-stack-import-rollback class="text-gc-12 text-tx3">
        {{ rollbackNotice }}
      </p>
    </section>
  </div>
</template>
