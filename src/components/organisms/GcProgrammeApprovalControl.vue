<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcProgrammeApprovalSummary from '@/components/molecules/GcProgrammeApprovalSummary.vue'
import GcRepositoryUnavailableState from '@/components/molecules/GcRepositoryUnavailableState.vue'
import { LOCAL_BRANCH_REF_PREFIX } from '@/constants/gitRefs'
import { PROGRAMME_COPY as copy, PROGRAMME_REPOSITORY_UNAVAILABLE } from '@/constants/programme'
import { programmeUnavailableKind } from '@/constants/programmeRepository'
import { useProgrammeOperationsStore } from '@/stores/programmeOperations'

const props = defineProps<{ repositoryPath: string | null }>()
const operations = useProgrammeOperationsStore()
const { programmes, snapshot, approvalStates } = storeToRefs(operations)
const programmeId = ref('')
const prId = ref('')
const targetBranch = ref('')
const confirmed = ref(false)
const busy = ref(false)
const currentSnapshot = computed(() => snapshot.value?.programme.id === programmeId.value ? snapshot.value : null)
const selectedPr = computed(() => currentSnapshot.value?.prs.find(pr => pr.id === prId.value) ?? null)
const unavailableKind = computed(() => selectedPr.value === null ? null : programmeUnavailableKind(selectedPr.value.repositoryState))
const approvalState = computed(() => approvalStates.value.find(state => state.prId === selectedPr.value?.id)?.state)
const programmeOptions = computed(() => [{ value: '', label: copy.selectProgramme },
  ...programmes.value.map(programme => ({ value: programme.id, label: programme.title }))])
const prOptions = computed(() => [{ value: '', label: copy.selectPr },
  ...(currentSnapshot.value?.prs.map(pr => ({ value: pr.id, label: `${pr.key} · ${pr.title}` })) ?? [])])
const canBuild = computed(() => !busy.value && props.repositoryPath !== null
  && selectedPr.value?.repositoryState.kind === 'available' && targetBranch.value.startsWith(LOCAL_BRANCH_REF_PREFIX))
const canStart = computed(() => canBuild.value && approvalState.value === 'approved'
  && selectedPr.value?.status !== 'in-progress' && selectedPr.value?.status !== 'merged'
  && selectedPr.value?.status !== 'ready-merge')
const canApprove = computed(() => canBuild.value && confirmed.value && approvalState.value !== undefined
  && approvalState.value !== 'approved' && selectedPr.value?.status !== 'merged')

function openControl(event: Event): void {
  if (event.currentTarget instanceof HTMLDetailsElement && event.currentTarget.open) {
    void operations.loadProgrammes().catch(() => undefined)
  }
}

watch(programmeId, id => {
  prId.value = ''
  confirmed.value = false
  if (id.length > 0) void operations.loadSnapshot(id).catch(() => undefined)
})
watch(selectedPr, pr => {
  targetBranch.value = pr?.source.kind === 'local' ? pr.source.branchRef : ''
})
watch([currentSnapshot, selectedPr, targetBranch, () => props.repositoryPath], () => { confirmed.value = false })

function request() {
  if (props.repositoryPath === null || selectedPr.value === null) return null
  return { programmeId: programmeId.value, prId: selectedPr.value.id, prKey: selectedPr.value.key,
    repositoryPath: props.repositoryPath, targetBranch: targetBranch.value, flowId: null }
}

async function approve(): Promise<void> {
  const build = request()
  const loaded = currentSnapshot.value
  const pr = selectedPr.value
  if (!canApprove.value || build === null || loaded === null || pr === null) return
  busy.value = true
  try {
    await operations.approve(build, loaded.programme.revision, pr.contentHash)
    await operations.loadSnapshot(build.programmeId)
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
    await operations.loadSnapshot(build.programmeId)
  } catch {
    return
  } finally {
    busy.value = false
  }
}

async function refresh(): Promise<void> {
  if (busy.value || programmeId.value.length === 0) return
  busy.value = true
  try {
    await operations.refresh(programmeId.value)
    await operations.loadSnapshot(programmeId.value)
  } catch {
    return
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <details class="programme-approval" data-ui="programme.approval" @toggle="openControl">
    <summary>{{ copy.control }}</summary>
    <div class="programme-approval__fields">
      <GcFormField :label="copy.programme"><GcSelect v-model="programmeId" :options="programmeOptions" :disabled="busy" data-ui="programme.select" /></GcFormField>
      <GcFormField :label="copy.prKey"><GcSelect v-model="prId" :options="prOptions" :disabled="busy || currentSnapshot === null" data-ui="programme.pr" /></GcFormField>
      <GcFormField :label="copy.targetBranch"><GcTextInput v-model="targetBranch" mono :disabled="busy" data-ui="programme.target" /></GcFormField>
    </div>
    <GcRepositoryUnavailableState v-if="unavailableKind !== null" :reason="PROGRAMME_REPOSITORY_UNAVAILABLE[unavailableKind]" />
    <GcRepositoryUnavailableState v-else-if="repositoryPath === null" reason="repository" />
    <template v-if="currentSnapshot !== null && selectedPr !== null && approvalState !== undefined">
      <GcProgrammeApprovalSummary :snapshot="currentSnapshot" :pr="selectedPr" :state="approvalState" />
      <GcFormField v-if="approvalState !== 'approved'" :label="copy.confirm" inline>
        <GcCheckbox v-model="confirmed" :label="copy.confirm" :disabled="!canBuild" data-ui="programme.confirm" />
      </GcFormField>
    </template>
    <div class="programme-approval__actions">
      <GcButton :disabled="!canApprove" data-ui="programme.approve" @click="void approve()">{{ copy.approveAction }}</GcButton>
      <GcButton :disabled="!canStart" data-ui="programme.start" @click="void start()">{{ copy.startAction }}</GcButton>
      <GcButton :disabled="busy || programmeId.length === 0" data-ui="programme.refresh" @click="void refresh()">{{ copy.refreshAction }}</GcButton>
    </div>
  </details>
</template>

<style scoped>
.programme-approval { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); padding: var(--gc-size-8); }
.programme-approval summary { cursor: pointer; color: var(--gc-tx2); font-size: var(--gc-size-12); }
.programme-approval__fields { display: grid; grid-template-columns: repeat(auto-fit, minmax(var(--gc-size-180), 1fr)); gap: var(--gc-size-8); padding-top: var(--gc-size-8); }
.programme-approval__actions { display: flex; flex-wrap: wrap; gap: var(--gc-size-8); padding-top: var(--gc-size-8); }
</style>
