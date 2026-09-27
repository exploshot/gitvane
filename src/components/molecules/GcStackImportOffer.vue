<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { isUnimportableBranch } from '@/composables/stackLaneLayout'

import GcButton from '@/components/atoms/GcButton.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import { STACK_IMPORT_VIEW_COPY } from '@/constants/stackImportView'
import {
  FOREIGN_STACK_TOOL_LABELS,
  STACK_COPY,
  STACK_MEMBERSHIP_KEEP_LABELS,
  STACK_MEMBERSHIP_KEEP_OPTIONS,
  STACK_IMPORT_VERIFICATION_REASON_LABELS,
  STACK_UNIMPORTABLE_REASON_LABELS,
} from '@/constants/stacks'
import { stackRefusalMessage, useStacksStore } from '@/stores/stacks'
import type { StackMembershipChoice, StackMembershipKeep } from '@/types/generated/bindings'

const props = defineProps<{ repoPath: string | null; reviewTarget?: string; reviewOpen?: boolean }>()
const emit = defineEmits<{ review: [open: boolean] }>()

const stacks = useStacksStore()
const state = computed(() => props.repoPath === null ? null : stacks.stateFor(props.repoPath))
const detection = computed(() => state.value?.importDetection ?? { kind: 'none' as const })
const showPreview = ref(false)
watch(() => props.reviewOpen, (open) => { if (open !== undefined) showPreview.value = open })

watch(showPreview, (open) => emit('review', open))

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

const unimportableRecords = computed(() => detection.value.kind === 'importable'
  ? [...new Map(detection.value.preview.unimportable.map((item) => [JSON.stringify([item.branchName, item.parentBranch, item.reason]), item])).values()] : [])

const importOwnership = computed(() => {
  if (detection.value.kind !== 'importable') return []
  const incoming = detection.value.preview.stacks
  return unimportableRecords.value.map((item) => {
    const owners = new Set<string>()
    const visited = new Set<string>()
    const pending = [item.branchName]
    if (item.parentBranch !== null) pending.push(item.parentBranch)
    while (pending.length > 0) {
      const current = pending.pop()
      if (current === undefined || visited.has(current)) continue
      visited.add(current)
      const matches = incoming.filter((stack) => stack.nodes.some((node) => node.branchName === current))
      if (matches.length > 0) {
        matches.forEach((stack) => owners.add(stack.id))
        continue
      }
      for (const ancestor of unimportableRecords.value) {
        if (ancestor.branchName === current && ancestor.parentBranch !== null) pending.push(ancestor.parentBranch)
      }
    }
    const [owner] = owners
    return { item, owner: owners.size === 1 ? owner : undefined }
  })
})
const reviewGraphs = computed(() => detection.value.kind === 'importable'
  ? detection.value.preview.stacks.map((stack) => ({
      stack, excluded: importOwnership.value.filter((entry) => entry.owner === stack.id).map((entry) => entry.item),
    })) : [])
const unownedRecords = computed(() => importOwnership.value.filter((entry) => entry.owner === undefined).map((entry) => entry.item))
const ownedRecords = computed(() => importOwnership.value.filter((entry) => entry.owner !== undefined).map((entry) => entry.item))

const bindingHints = computed(() => detection.value.kind === 'importable'
  ? [...new Map(detection.value.preview.bindingHints.map((hint) => [JSON.stringify([hint.branchName, hint.changeRequestNumber]), hint])).values()] : [])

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

function membershipLabel(stackId: string, branchName: string): string {
  const choice = membershipChoices.value.find((entry) => entry.importedStackId === stackId && entry.branchName === branchName)
  return choice === undefined ? STACK_IMPORT_VIEW_COPY.newBranch : STACK_MEMBERSHIP_KEEP_LABELS[keepFor(choice)]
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

  <div v-else-if="detection.kind === 'importable'" data-ui="stacks.import-offer" class="stack-import-offer" :class="{ reviewing: showPreview }">
    <p v-if="state?.importReoffered === true" role="status" data-stack-import-reoffer class="text-gc-11_5 text-tx3">{{ STACK_COPY.reimportOffer }}</p>
    <div v-if="!showPreview" role="status" class="stack-import-summary">
      <p class="min-w-0 flex-1 text-gc-12_5 text-tx">{{ STACK_COPY.importOfferHeading(FOREIGN_STACK_TOOL_LABELS[detection.tool]) }}</p>
      <p class="text-gc-11_5 text-tx3">{{ detection.preview.snapshot.location }}</p>
      <div class="stack-import-mini" data-stack-import-mini>
        <GcStackLaneGraph v-for="{ stack, excluded } in reviewGraphs" :key="stack.id" :stack="stack" :unimportable-items="excluded" compact />
      </div>
      <div class="flex flex-wrap gap-gc-8">
        <GcButton data-stack-open-import-preview variant="primary" @click="openPreview">{{ STACK_COPY.importOfferAction }}</GcButton>
        <GcButton data-stack-dismiss-import @click="dismiss">{{ STACK_COPY.importOfferDismiss }}</GcButton>
      </div>
    </div>
    <p v-if="showPreview && props.reviewTarget !== undefined" class="text-gc-12 text-tx2">{{ STACK_COPY.importOfferHeading(FOREIGN_STACK_TOOL_LABELS[detection.tool]) }}</p>
    <Teleport v-if="showPreview" :to="props.reviewTarget ?? 'body'" :disabled="props.reviewTarget === undefined">
      <section data-ui="stacks.import-preview" :aria-label="STACK_COPY.importPreviewHeading" class="flex flex-col gap-gc-8">
        <GcSectionLabel :label="STACK_COPY.importPreviewHeading" />
        <p data-stack-import-stack-count class="text-gc-12_5 text-tx2">{{ STACK_COPY.importPreviewStacks(importableStackCount) }}</p>

        <p class="stack-import-banner">{{ STACK_IMPORT_VIEW_COPY.handoff }}</p>
        <section v-for="{ stack, excluded } in reviewGraphs" :key="stack.id" :data-stack-import-tree="stack.id" class="stack-import-tree">
          <div class="stack-import-tree-heading">
            <span>{{ STACK_COPY.importTrunk(stack.trunkBranch) }}</span>
            <span>{{ STACK_IMPORT_VIEW_COPY.membership }}</span>
            <span>{{ STACK_IMPORT_VIEW_COPY.providerBinding }}</span>
          </div>
          <GcStackLaneGraph :stack="stack" :unimportable-items="excluded">
            <template #state="{ row }">
              <span v-if="isUnimportableBranch(row.branchName, stack, excluded)" class="text-red">
                {{ excluded.filter((item) => item.branchName === row.branchName).map((item) => STACK_UNIMPORTABLE_REASON_LABELS[item.reason]).join(', ') }}
              </span>
              <span v-else-if="row.node !== null">
                <span v-if="alreadyImported(stack.id, row.branchName)" :data-stack-import-retained="row.branchName" class="ml-gc-4 text-tx3">{{ STACK_COPY.importPreviewAlreadyImported }}</span>
                <span v-else-if="membershipChoices.some((choice) => choice.importedStackId === stack.id && choice.branchName === row.branchName)" class="text-amber">{{ membershipLabel(stack.id, row.branchName) }}</span>
                <span v-else class="text-green">{{ STACK_IMPORT_VIEW_COPY.newBranch }}</span>
              </span>
            </template>
            <template #details="{ row }">
              <span v-if="row.node === null && row.parentBranch !== null">{{ STACK_COPY.importParent(row.parentBranch, true) }}</span>
              <div v-if="row.node !== null" :data-stack-import-node="row.branchName" class="stack-import-node-details">
                <span v-for="edge in stack.edges.filter((entry) => entry.childBranch === row.branchName)" :key="edge.parentBranch" :data-stack-import-parent="edge.parentBranch">
                  {{ STACK_COPY.importParent(edge.parentBranch, edge.primary) }}
                </span>
                <span v-if="row.node.providerBinding !== null">{{ STACK_COPY.importPreviewBindingHint(row.branchName, row.node.providerBinding.changeRequestNumber) }}</span>
                <span v-for="hint in bindingHints.filter((entry) => entry.branchName === row.branchName && entry.changeRequestNumber !== row.node?.providerBinding?.changeRequestNumber)" :key="hint.changeRequestNumber">
                  {{ STACK_COPY.importPreviewBindingHint(row.branchName, hint.changeRequestNumber) }}
                </span>
              </div>
            </template>
          </GcStackLaneGraph>
        </section>

        <section v-if="unownedRecords.length > 0" data-stack-import-unowned>
          <h4>{{ STACK_IMPORT_VIEW_COPY.unowned }}</h4>
          <ul>
            <li v-for="item in unownedRecords" :key="JSON.stringify([item.branchName, item.parentBranch, item.reason])"
              :data-stack-import-unimportable="item.branchName" :data-stack-import-unimportable-parent="item.parentBranch" class="stack-import-unimportable">
              {{ item.branchName }} <span v-if="item.parentBranch !== null">{{ STACK_COPY.importParent(item.parentBranch, false) }}</span> — {{ STACK_UNIMPORTABLE_REASON_LABELS[item.reason] }}
            </li>
          </ul>
        </section>

        <template v-if="detection.preview.unimportable.length > 0">
          <p data-stack-import-unimportable-count class="text-gc-12_5 text-tx2">
            {{ STACK_COPY.importPreviewUnimportable(detection.preview.unimportable.length) }}
          </p>
          <ul class="flex flex-col gap-gc-4">
            <li
              v-for="item in ownedRecords" :key="JSON.stringify([item.branchName, item.parentBranch, item.reason])"
              :data-stack-import-unimportable="item.branchName" :data-stack-import-unimportable-parent="item.parentBranch" class="stack-import-unimportable"
            >
              {{ item.branchName }} <span v-if="item.parentBranch !== null">{{ STACK_COPY.importParent(item.parentBranch, false) }}</span> — {{ STACK_UNIMPORTABLE_REASON_LABELS[item.reason] }}
            </li>
          </ul>
        </template>

        <template v-if="detection.preview.bindingHints.length > 0">
          <p data-stack-import-binding-hint-count class="text-gc-12_5 text-tx2">
            {{ STACK_COPY.importPreviewBindingHints(detection.preview.bindingHints.length) }}
          </p>
          <ul class="flex flex-col gap-gc-4">
            <li
              v-for="hint in bindingHints" :key="JSON.stringify([hint.branchName, hint.changeRequestNumber])"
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
                <label v-for="keep in STACK_MEMBERSHIP_KEEP_OPTIONS" :key="keep" class="stack-import-choice" :class="{ selected: keepFor(choice) === keep }">
                  <input
                    type="radio" :name="choiceKey(choice)" :value="keep" :checked="keepFor(choice) === keep"
                    :disabled="state?.importBusy === true"
                    :data-stack-import-membership-option="`${choice.branchName}:${keep}`"
                    @change="selectKeep(choice, keep)"
                  >
                  <span>{{ STACK_MEMBERSHIP_KEEP_LABELS[keep] }}<small class="block text-tx3">{{ keep === 'existing' ? choice.existingStackId : choice.importedStackId }}</small></span>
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
    </Teleport>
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

<style scoped>
.stack-import-offer {
  margin: var(--gc-size-10) var(--gc-size-14);
  padding: var(--gc-size-12);
  border: var(--gc-size-1) dashed var(--gc-bd);
  border-radius: var(--gc-size-8);
  background: var(--gc-panel);
  min-width: 0;
}
.stack-import-offer.reviewing { border-style: solid; }
.stack-import-summary { display: flex; flex-direction: column; gap: var(--gc-size-8); }
.stack-import-mini { max-height: var(--gc-size-238); overflow: auto; }
.stack-import-banner { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); padding: var(--gc-size-10) var(--gc-size-12); font-size: var(--gc-size-12); color: var(--gc-tx2); }
.stack-import-tree { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); overflow: auto; }
.stack-import-tree-heading { display: flex; justify-content: space-between; gap: var(--gc-size-12); padding: var(--gc-size-10) var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd); font-size: var(--gc-size-11); color: var(--gc-tx3); }
.stack-import-node-details { display: flex; flex-direction: column; gap: var(--gc-size-2); font-size: var(--gc-size-11); color: var(--gc-tx3); }
.stack-import-unimportable { border-left: var(--gc-size-2) dashed var(--gc-red); padding: var(--gc-size-4) var(--gc-size-8); color: var(--gc-red); font-size: var(--gc-size-12); }
.stack-import-choice { display: flex; align-items: center; gap: var(--gc-size-10); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); padding: var(--gc-size-8) var(--gc-size-10); min-height: var(--gc-size-40); cursor: pointer; }
.stack-import-choice.selected { border-color: var(--gc-ac); background: var(--gc-panel); }
</style>
