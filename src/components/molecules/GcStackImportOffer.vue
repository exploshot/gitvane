<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import {
  FOREIGN_STACK_TOOL_LABELS,
  STACK_COPY,
  STACK_MEMBERSHIP_KEEP_LABELS,
  STACK_MEMBERSHIP_KEEP_OPTIONS,
  STACK_IMPORT_VERIFICATION_REASON_LABELS,
  STACK_UNIMPORTABLE_REASON_LABELS,
} from '@/constants/stacks'
import { orderStackNodes } from '@/composables/useStackPlan'
import { stackRefusalMessage, useStacksStore } from '@/stores/stacks'
import type { StackMembershipChoice, StackMembershipKeep } from '@/types/generated/bindings'

const props = defineProps<{ repoPath: string | null }>()

const stacks = useStacksStore()
const state = computed(() => props.repoPath === null ? null : stacks.stateFor(props.repoPath))
const detection = computed(() => state.value?.importDetection ?? { kind: 'none' as const })
const showPreview = ref(false)

const importError = computed(() => {
  const error = state.value?.importError ?? null
  return error === null ? null : stackRefusalMessage(error)
})
const membershipChoices = computed<readonly StackMembershipChoice[]>(
  () => detection.value.kind === 'importable' ? detection.value.preview.membershipChoices : [],
)
const membershipBranchCount = computed(() => new Set(membershipChoices.value.map((choice) => choice.branchName)).size)

function alreadyImported(stackId: string, branchName: string): boolean {
  return state.value?.stacks.some((stack) => stack.id === stackId && stack.nodes.some((node) => node.branchName === branchName)) === true
    && !membershipChoices.value.some((choice) => choice.importedStackId === stackId && choice.branchName === branchName)
}

const importableStackCount = computed(() => detection.value.kind === 'importable'
  ? detection.value.preview.stacks.filter((stack) =>
      stack.nodes.some((node) => !alreadyImported(stack.id, node.branchName))).length
  : 0)

const keepByChoice = ref<Record<string, StackMembershipKeep>>({})

function choiceKey(choice: StackMembershipChoice): string {
  return `${choice.branchName}\u0000${choice.existingStackId}\u0000${choice.importedStackId}`
}

function keepFor(choice: StackMembershipChoice): StackMembershipKeep {
  const chosen = keepByChoice.value[choiceKey(choice)]
  return chosen === undefined ? choice.keep : chosen
}

function selectKeep(choice: StackMembershipChoice, keep: StackMembershipKeep): void {
  keepByChoice.value = { ...keepByChoice.value, [choiceKey(choice)]: keep }
}

const selectedChoices = computed<StackMembershipChoice[]>(
  () => membershipChoices.value.map((choice) => ({ ...choice, keep: keepFor(choice) })),
)

watch(
  () => detection.value.kind === 'importable'
    ? `${detection.value.tool}:${detection.value.preview.snapshot.location}:${detection.value.preview.snapshot.digest}` : null,
  () => { keepByChoice.value = {}; showPreview.value = false },
)

function openPreview(): void {
  showPreview.value = true
}

async function confirm(): Promise<void> {
  const current = detection.value
  const repoPath = props.repoPath
  if (repoPath === null || current.kind !== 'importable') return
  const imported = await stacks.confirmImport(repoPath, current.preview, current.tool, selectedChoices.value)
  if (imported) showPreview.value = false
}

async function retryDetection(): Promise<void> {
  if (props.repoPath !== null) await stacks.detectImportable(props.repoPath)
}

function dismiss(): void {
  if (props.repoPath !== null) stacks.dismissImportOffer(props.repoPath)
}

function dismissHandoff(): void {
  if (props.repoPath !== null) stacks.dismissHandoffNotice(props.repoPath)
}
</script>

<template>
  <div v-if="detection.kind === 'unsupportedVersion'" role="status" data-ui="stacks.import-unsupported" class="flex items-center gap-gc-8 border-b border-bd bg-panel px-gc-12 py-gc-8">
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
      <p data-stack-import-stack-count class="text-gc-12_5 text-tx2">{{ STACK_COPY.importPreviewStacks(importableStackCount) }}</p>

      <section v-for="stack in detection.preview.stacks" :key="stack.id" :data-stack-import-tree="stack.id" class="flex flex-col gap-gc-4">
        <p class="text-gc-12_5 font-semibold text-tx">{{ STACK_COPY.importTrunk(stack.trunkBranch) }}</p>
        <ul class="flex flex-col gap-gc-4">
          <li v-for="node in orderStackNodes(stack)" :key="node.branchName" :data-stack-import-node="node.branchName" class="text-gc-12 text-tx2">
            <span class="font-mono">{{ node.branchName }}</span>
            <span v-if="alreadyImported(stack.id, node.branchName)" :data-stack-import-retained="node.branchName" class="ml-gc-4">{{ STACK_COPY.importPreviewAlreadyImported }}</span>
            <p v-for="edge in stack.edges.filter((entry) => entry.childBranch === node.branchName)" :key="edge.parentBranch" :data-stack-import-parent="edge.parentBranch">
              {{ STACK_COPY.importParent(edge.parentBranch, edge.primary) }}
            </p>
            <p v-if="node.providerBinding !== null">{{ STACK_COPY.importPreviewBindingHint(node.branchName, node.providerBinding.changeRequestNumber) }}</p>
            <p v-for="hint in detection.preview.bindingHints.filter((entry) => entry.branchName === node.branchName && entry.changeRequestNumber !== node.providerBinding?.changeRequestNumber)" :key="hint.changeRequestNumber">
              {{ STACK_COPY.importPreviewBindingHint(node.branchName, hint.changeRequestNumber) }}
            </p>
          </li>
        </ul>
      </section>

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
        <p data-stack-import-membership-note class="text-gc-12_5 text-tx2">{{ STACK_COPY.importPreviewMembershipChoice(membershipBranchCount) }}</p>
        <ul class="flex flex-col gap-gc-8">
          <li
            v-for="choice in detection.preview.membershipChoices" :key="choiceKey(choice)"
            :data-stack-import-membership="choice.branchName" class="flex flex-col gap-gc-4 text-gc-12 text-tx3"
          >
            <span class="font-mono">{{ choice.branchName }}</span>
            <div role="radiogroup" :aria-label="choice.branchName" class="flex flex-col gap-gc-4">
              <label v-for="keep in STACK_MEMBERSHIP_KEEP_OPTIONS" :key="keep" class="flex items-center gap-gc-4">
                <input
                  type="radio" :name="choiceKey(choice)" :value="keep" :checked="keepFor(choice) === keep"
                  :disabled="state?.importBusy === true"
                  :data-stack-import-membership-option="`${choice.branchName}:${keep}`"
                  @change="selectKeep(choice, keep)"
                >
                <span>{{ STACK_MEMBERSHIP_KEEP_LABELS[keep] }}</span>
              </label>
            </div>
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
    </section>
  </div>

  <div v-else-if="state?.showHandoffNotice === true" role="status" data-ui="stacks.import-handoff" class="flex items-center gap-gc-8 border-b border-bd bg-passed px-gc-12 py-gc-8">
    <div class="min-w-0 flex-1 text-gc-12_5 text-tx">
      <p>{{ STACK_COPY.importHandoff(state.handoffTool !== null ? FOREIGN_STACK_TOOL_LABELS[state.handoffTool] : '') }}</p>
      <p v-if="state.unverifiedImportHintCount > 0" data-stack-import-unverified-hints>
        {{ STACK_COPY.importUnverifiedBindingHints(state.unverifiedImportHintCount) }}
      </p>
      <ul v-if="state.verificationIssues.length > 0" data-stack-import-verification-issues>
        <li v-for="issue in state.verificationIssues" :key="`${issue.hint.branchName}:${issue.hint.changeRequestNumber}`">
          {{ STACK_COPY.importPreviewBindingHint(issue.hint.branchName, issue.hint.changeRequestNumber) }}:
          {{ STACK_IMPORT_VERIFICATION_REASON_LABELS[issue.reason] }}
        </li>
      </ul>
    </div>
    <GcButton data-stack-dismiss-handoff @click="dismissHandoff">{{ STACK_COPY.importHandoffDismiss }}</GcButton>
  </div>
  <div v-if="state?.importDetectionError" role="alert" data-stack-import-detection-error class="flex items-center gap-gc-8 border-b border-bd px-gc-12 py-gc-8">
    <p class="min-w-0 flex-1 text-gc-12 text-red">
      {{ STACK_COPY.importDetectionFailed }} {{ stackRefusalMessage(state.importDetectionError) }}
    </p>
    <GcButton data-stack-retry-import-detection :disabled="state.importBusy || state.importDetectionBusy" @click="retryDetection">{{ STACK_COPY.importDetectionRetry }}</GcButton>
  </div>
</template>
