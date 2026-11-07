<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcMultiplanApprovalSummary from '@/components/molecules/GcMultiplanApprovalSummary.vue'
import GcRepositoryUnavailableState from '@/components/molecules/GcRepositoryUnavailableState.vue'
import { LOCAL_BRANCH_REF_PREFIX } from '@/constants/gitRefs'
import { MULTIPLAN_COPY as copy, MULTIPLAN_REPOSITORY_UNAVAILABLE } from '@/constants/multiplan'
import { useMultiplanRepositoryKind } from '@/composables/useMultiplanRepositoryKind'
import { useMultiplanStore } from '@/stores/multiplan'
import { useMultiplanOperationsStore } from '@/stores/multiplanOperations'

const props = defineProps<{ repositoryPath: string | null }>()
const operations = useMultiplanOperationsStore()
const { snapshot, approvalStates } = storeToRefs(operations)
const { selectedId } = storeToRefs(useMultiplanStore())
const multiplanId = computed(() => selectedId.value ?? '')
const opened = ref(false)
const prId = ref('')
const targetBranch = ref('')
const confirmed = ref(false)
const busy = ref(false)
const snapshotLoads = ref(0)
const currentSnapshot = computed(() => snapshot.value?.multiplan.id === multiplanId.value ? snapshot.value : null)
const selectedPr = computed(() => currentSnapshot.value?.prs.find(pr => pr.id === prId.value) ?? null)
const { kindFor } = useMultiplanRepositoryKind()
const unavailableKind = computed(() => selectedPr.value === null ? null : kindFor(selectedPr.value))
const approvalState = computed(() => approvalStates.value.find(state => state.prId === selectedPr.value?.id)?.state)
const prOptions = computed(() => [{ value: '', label: copy.selectPr },
  ...(currentSnapshot.value?.prs.map(pr => ({ value: pr.id, label: `${pr.key} · ${pr.title}` })) ?? [])])
const canBuild = computed(() => !busy.value && props.repositoryPath !== null
  && selectedPr.value?.repositoryState.kind === 'available' && targetBranch.value.startsWith(LOCAL_BRANCH_REF_PREFIX))
const canStart = computed(() => canBuild.value && approvalState.value === 'approved'
  && selectedPr.value?.status !== 'in-progress' && selectedPr.value?.status !== 'merged'
  && selectedPr.value?.status !== 'ready-merge')
const approveDisabledReason = computed<string | undefined>(() => {
  if (busy.value) return copy.approveBusy
  if (currentSnapshot.value === null) return snapshotLoads.value > 0 ? copy.approveLoading : copy.approveStateUnavailable
  if (selectedPr.value === null) return copy.approveNeedsPr
  if (approvalState.value === undefined) return copy.approveStateUnavailable
  if (selectedPr.value.status === 'merged') return copy.approveMerged
  if (approvalState.value === 'approved') return copy.approveAlready
  if (props.repositoryPath === null || selectedPr.value.repositoryState.kind !== 'available') return copy.approveUnavailable
  if (!targetBranch.value.startsWith(LOCAL_BRANCH_REF_PREFIX)) return copy.approveBranch(LOCAL_BRANCH_REF_PREFIX)
  if (!confirmed.value) return copy.approveNeedsConfirmation
  return undefined
})
const canApprove = computed(() => approveDisabledReason.value === undefined)

function toggleControl(event: Event): void {
  if (event.currentTarget instanceof HTMLDetailsElement) opened.value = event.currentTarget.open
}

watch(multiplanId, () => {
  prId.value = ''
  confirmed.value = false
})
watch([multiplanId, opened], ([id, open]) => {
  if (!open || id.length === 0) return
  snapshotLoads.value += 1
  void operations.loadSnapshot(id).catch(() => undefined).finally(() => { snapshotLoads.value -= 1 })
}, { immediate: true })
watch(selectedPr, pr => {
  targetBranch.value = pr?.source.kind === 'local' ? pr.source.branchRef : ''
})
watch([currentSnapshot, selectedPr, targetBranch, () => props.repositoryPath], () => { confirmed.value = false })

function request() {
  if (props.repositoryPath === null || selectedPr.value === null) return null
  return { multiplanId: multiplanId.value, prId: selectedPr.value.id, prKey: selectedPr.value.key,
    repositoryPath: props.repositoryPath, targetBranch: targetBranch.value, flowId: null }
}

async function approve(): Promise<void> {
  const build = request()
  const loaded = currentSnapshot.value
  const pr = selectedPr.value
  if (!canApprove.value || build === null || loaded === null || pr === null) return
  busy.value = true
  try {
    await operations.approve(build, loaded.multiplan.revision, pr.contentHash)
    await operations.loadSnapshot(build.multiplanId)
  } catch {
    return
  } finally {
    confirmed.value = false
    busy.value = false
  }
}

async function start(): Promise<void> {
  const build = request()
  if (!canStart.value || build === null) return
  busy.value = true
  try {
    await operations.start(build)
    await operations.loadSnapshot(build.multiplanId)
  } catch {
    return
  } finally {
    busy.value = false
  }
}

async function refresh(): Promise<void> {
  if (busy.value || multiplanId.value.length === 0) return
  busy.value = true
  try {
    await operations.refresh(multiplanId.value)
    await operations.loadSnapshot(multiplanId.value)
  } catch {
    return
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <details class="multiplan-approval" data-ui="multiplan.approval" @toggle="toggleControl">
    <summary>{{ copy.control }}</summary>
    <div class="multiplan-approval__fields">
      <GcFormField :label="copy.prKey"><GcSelect v-model="prId" surface="raised" :options="prOptions" :disabled="busy || currentSnapshot === null" data-ui="multiplan.pr" /></GcFormField>
      <GcFormField :label="copy.targetBranch"><GcTextInput v-model="targetBranch" mono :disabled="busy" data-ui="multiplan.target" /></GcFormField>
    </div>
    <GcRepositoryUnavailableState v-if="unavailableKind !== null" :reason="MULTIPLAN_REPOSITORY_UNAVAILABLE[unavailableKind]" />
    <GcRepositoryUnavailableState v-else-if="repositoryPath === null" reason="repository" />
    <template v-if="currentSnapshot !== null && selectedPr !== null && approvalState !== undefined">
      <GcMultiplanApprovalSummary :snapshot="currentSnapshot" :pr="selectedPr" :state="approvalState" />
      <GcFormField v-if="approvalState !== 'approved'" :label="copy.confirm" inline>
        <GcCheckbox v-model="confirmed" :label="copy.confirm" :disabled="!canBuild" data-ui="multiplan.confirm" />
      </GcFormField>
    </template>
    <div class="multiplan-approval__actions">
      <GcButton :disabled="!canApprove" :title="approveDisabledReason" data-ui="multiplan.approve" @click="void approve()">{{ copy.approveAction }}</GcButton>
      <GcButton :disabled="!canStart" data-ui="multiplan.start" @click="void start()">{{ copy.startAction }}</GcButton>
      <GcButton :disabled="busy || multiplanId.length === 0" data-ui="multiplan.refresh" @click="void refresh()">{{ copy.refreshAction }}</GcButton>
      <small v-if="approveDisabledReason !== undefined" data-ui="multiplan.approve-hint">{{ approveDisabledReason }}</small>
    </div>
  </details>
</template>

<style scoped>
.multiplan-approval { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); padding: var(--gc-size-8); }
.multiplan-approval summary { cursor: pointer; color: var(--gc-tx2); font-size: var(--gc-size-12); }
.multiplan-approval__fields { display: grid; grid-template-columns: repeat(auto-fit, minmax(var(--gc-size-180), 1fr)); gap: var(--gc-size-8); padding-top: var(--gc-size-8); }
.multiplan-approval__actions small { flex-basis: 100%; color: var(--gc-tx3); font-size: var(--gc-size-11); }
.multiplan-approval__actions { display: flex; flex-wrap: wrap; gap: var(--gc-size-8); padding-top: var(--gc-size-8); }
</style>
