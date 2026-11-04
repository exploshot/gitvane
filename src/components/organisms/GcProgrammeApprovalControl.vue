<script setup lang="ts">
import { computed, ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { PROGRAMME_COPY as copy } from '@/constants/programme'
import { useProgrammeOperationsStore } from '@/stores/programmeOperations'

const props = defineProps<{ repositoryPath: string | null }>()
const operations = useProgrammeOperationsStore()
const programmeId = ref('')
const prKey = ref('')
const revision = ref('')
const contentHash = ref('')
const targetBranch = ref('')
const busy = ref(false)
const validRevision = computed(() => Number.isSafeInteger(Number(revision.value)) && Number(revision.value) >= 0)
const validHash = computed(() => /^[0-9a-f]{64}$/.test(contentHash.value))
const canStart = computed(() => !busy.value && props.repositoryPath !== null
  && programmeId.value.trim().length > 0 && prKey.value.trim().length > 0
  && targetBranch.value.startsWith('refs/heads/'))
const canApprove = computed(() => canStart.value && revision.value.trim().length > 0
  && validRevision.value && validHash.value)

function request() {
  if (props.repositoryPath === null) return null
  return { programmeId: programmeId.value.trim(), prKey: prKey.value.trim(),
    repositoryPath: props.repositoryPath, targetBranch: targetBranch.value, flowId: null }
}

async function approve(): Promise<void> {
  if (!canApprove.value) return
  const build = request()
  if (build === null) return
  busy.value = true
  try {
    await operations.approve(build, Number(revision.value), contentHash.value)
  } catch {
    return
  } finally {
    busy.value = false
  }
}

async function start(): Promise<void> {
  if (!canStart.value) return
  const build = request()
  if (build === null) return
  busy.value = true
  try {
    await operations.startByKey(build)
  } catch {
    return
  } finally {
    busy.value = false
  }
}

async function refresh(): Promise<void> {
  if (busy.value || programmeId.value.trim().length === 0) return
  busy.value = true
  try {
    await operations.refresh(programmeId.value.trim())
  } catch {
    return
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <details class="programme-approval" data-ui="programme.approval">
    <summary>{{ copy.control }}</summary>
    <div class="programme-approval__fields">
      <GcFormField :label="copy.programmeId"><GcTextInput v-model="programmeId" /></GcFormField>
      <GcFormField :label="copy.prKey"><GcTextInput v-model="prKey" /></GcFormField>
      <GcFormField :label="copy.revision"><GcTextInput v-model="revision" mono /></GcFormField>
      <GcFormField :label="copy.contentHash"><GcTextInput v-model="contentHash" mono /></GcFormField>
      <GcFormField :label="copy.targetBranch"><GcTextInput v-model="targetBranch" mono /></GcFormField>
    </div>
    <div class="programme-approval__actions">
      <GcButton :disabled="!canApprove" @click="void approve()">{{ copy.approveAction }}</GcButton>
      <GcButton :disabled="!canStart" @click="void start()">{{ copy.startAction }}</GcButton>
      <GcButton :disabled="busy || programmeId.trim().length === 0" @click="void refresh()">{{ copy.refreshAction }}</GcButton>
    </div>
  </details>
</template>

<style scoped>
.programme-approval { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); padding: var(--gc-size-8); }
.programme-approval summary { cursor: pointer; color: var(--gc-tx2); font-size: var(--gc-size-12); }
.programme-approval__fields { display: grid; grid-template-columns: repeat(auto-fit, minmax(11rem, 1fr)); gap: var(--gc-size-8); padding-top: var(--gc-size-8); }
.programme-approval__actions { display: flex; gap: var(--gc-size-8); padding-top: var(--gc-size-8); }
</style>
