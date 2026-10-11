<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import GcRadio from '@/components/atoms/GcRadio.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import GcModal from '@/components/atoms/GcModal.vue'
import { isRecord } from '@/composables/validation'
import { HISTORY_PURGE_COPY as copy, HISTORY_SIZE_CONTROL_MAX_CODE, HISTORY_SIZE_DELETE_CODE,
  HISTORY_SIZE_JOB_PREFIX, HISTORY_SIZE_OID_HEX_LENGTH, HISTORY_SIZE_PATH_LIMIT,
  HISTORY_SIZE_RESULT_LIMIT, HISTORY_SIZE_SCHEMA_VERSION, HISTORY_SIZE_SNAPSHOT_HEX_LENGTH,
  HISTORY_SIZE_UNAVAILABLE_REASONS } from '@/constants/historyPurge'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import { useMessagesStore } from '@/stores/messages'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import type { RemoteRef } from '@/types/generated/bindings'
import type { HistorySizeOutcome } from '@/types/generated/bindings'
import { toIpcError } from '@/utils/ipcError'
import { issueJobId } from '@/utils/jobId'

const purge = useHistoryPurgeStore()
const messages = useMessagesStore()
const { sessionId, repoPath, step, pathsText, exactAuditPaths, refsText, allRefs, secretsText, keepEmpty, addToGitignore,
  confirmationName, finalizeConfirmed, busy, purgeJob, progress, cancelling, error, previewReport, report, repositoryName,
  canConfirm, validInput, purges, existing } = storeToRefs(purge)
const selectedRemote = ref<RemoteRef | null>(null)
const remoteConfirmed = ref(false)
const pushPending = ref(false)
const pushedRefs = ref<string[]>([])
const sizeAudit = ref<HistorySizeOutcome | null>(null)
const sizeAuditBusy = ref(false)
const selectedAuditPaths = ref<string[]>([])
let auditScopeVersion = 0
const activeReport = computed(() => step.value === 'result' ? report.value : previewReport.value)
const readySizeAudit = computed(() => {
  const outcome = sizeAudit.value
  return outcome?.status === 'ready' ? outcome.data : null
})
const HEX = /^[0-9a-f]+$/u

function isHex(value: unknown, length: number): boolean {
  return typeof value === 'string' && value.length === length && HEX.test(value)
}

function isAuditPath(value: unknown): boolean {
  return typeof value === 'string' && value.length > 0 && value.length <= HISTORY_SIZE_PATH_LIMIT
    && value.trim() === value && ![...value].some(character => {
      const code = character.codePointAt(0)
      return code !== undefined && (code <= HISTORY_SIZE_CONTROL_MAX_CODE || code === HISTORY_SIZE_DELETE_CODE)
    }) && !value.includes('\\')
    && value.split('/').every(segment => segment !== '' && segment !== '.' && segment !== '..')
}

function isHistorySizeOutcome(value: unknown): value is HistorySizeOutcome {
  if (!isRecord(value)) return false
  if (value.status === 'unavailable') {
    const data = value.data
    return isRecord(data) && HISTORY_SIZE_UNAVAILABLE_REASONS.some(reason => reason === data.reason)
  }
  if (value.status !== 'ready' || !isRecord(value.data)) return false
  const report = value.data
  if (report.schemaVersion !== HISTORY_SIZE_SCHEMA_VERSION || !isHex(report.snapshot, HISTORY_SIZE_SNAPSHOT_HEX_LENGTH)
    || !Number.isSafeInteger(report.estimatedReclaimableBytes) || Number(report.estimatedReclaimableBytes) < 0
    || !Array.isArray(report.blobs) || report.blobs.length > HISTORY_SIZE_RESULT_LIMIT) return false
  return report.blobs.every(blob => isRecord(blob) && isAuditPath(blob.path)
    && isHex(blob.oid, HISTORY_SIZE_OID_HEX_LENGTH)
    && isHex(blob.firstCommit, HISTORY_SIZE_OID_HEX_LENGTH)
    && isHex(blob.lastCommit, HISTORY_SIZE_OID_HEX_LENGTH)
    && Number.isSafeInteger(blob.sizeBytes) && Number(blob.sizeBytes) >= 0
    && typeof blob.atHead === 'boolean'
    && typeof blob.retainedAtHead === 'boolean'
    && (!blob.atHead || blob.retainedAtHead))
}

watch(sessionId, () => {
  selectedRemote.value = null
  remoteConfirmed.value = false
  pushedRefs.value = []
  pushPending.value = false
  sizeAudit.value = null
  sizeAuditBusy.value = false
  selectedAuditPaths.value = []
})
watch([allRefs, refsText], () => {
  auditScopeVersion += 1
  if (sizeAudit.value?.status === 'ready') sizeAudit.value = null
  sizeAuditBusy.value = false
  selectedAuditPaths.value = []
}, { flush: 'sync' })
watch(selectedRemote, () => { remoteConfirmed.value = false })

async function pushRemote(): Promise<void> {
  const path = repoPath.value
  const remote = selectedRemote.value
  if (path === null || remote === null || !remoteConfirmed.value || pushPending.value) return
  const activeSession = sessionId.value
  pushPending.value = true
  try {
    const result = await commands.pushRefspec(path, {
      remoteName: remote.remote, sourceBranch: remote.branch, destinationBranch: remote.branch,
      expectedRemoteOid: remote.oldRemoteOid,
    })
    if (sessionId.value !== activeSession) return
    if (result.status === 'error') {
      messages.add({ key: `history-purge:push:${path}:${remote.refName}`, severity: 'error', source: copy.title,
        text: result.error.message })
      return
    }
    pushedRefs.value = [...pushedRefs.value, remote.refName]
    selectedRemote.value = null
  } catch (reason: unknown) {
    if (sessionId.value === activeSession) messages.add({ key: `history-purge:push:${path}:${remote.refName}`,
      severity: 'error', source: copy.title, text: toIpcError(reason, copy.failed).message })
  } finally {
    if (sessionId.value === activeSession) pushPending.value = false
  }
}

function back(): void {
  if (step.value === 'confirm') step.value = 'preview'
  else if (step.value === 'preview') step.value = 'paths'
}

async function loadSizeAudit(): Promise<void> {
  const path = repoPath.value
  if (path === null || sizeAuditBusy.value) return
  const activeSession = sessionId.value
  const activeScopeVersion = auditScopeVersion
  const scope = purge.request(true).refs
  sizeAuditBusy.value = true
  try {
    const job = await issueJobId(`${HISTORY_SIZE_JOB_PREFIX}${crypto.randomUUID()}`)
    if (sessionId.value !== activeSession || auditScopeVersion !== activeScopeVersion) return
    const result = await commandsForOwner(purge).getHistorySize(path, scope, job)
    if (sessionId.value !== activeSession || auditScopeVersion !== activeScopeVersion || isSuperseded(result)) return
    if (result.status === 'error') {
      sizeAudit.value = null
      messages.add({ key: `history-purge:size:${path}`, identity: { kind: 'history-purge', subject: `${path}:size` }, severity: 'error', source: copy.title,
        text: result.error.message })
    }
    else if (isHistorySizeOutcome(result.data)) {
      sizeAudit.value = result.data
      if (result.data.status === 'unavailable') messages.add({ key: `history-purge:size:${path}`,
        identity: { kind: 'history-purge', subject: `${path}:size` }, severity: 'warning', source: copy.title, text: copy.sizeAuditUnavailable })
    }
    else {
      sizeAudit.value = null
      messages.add({ key: `history-purge:size:${path}`, identity: { kind: 'history-purge', subject: `${path}:size` }, severity: 'error', source: copy.title,
        text: copy.failed })
    }
  } catch (reason: unknown) {
    if (sessionId.value === activeSession && auditScopeVersion === activeScopeVersion) {
      sizeAudit.value = null
      messages.add({ key: `history-purge:size:${path}`, identity: { kind: 'history-purge', subject: `${path}:size` }, severity: 'error', source: copy.title,
        text: toIpcError(reason, copy.failed).message })
    }
  } finally {
    if (sessionId.value === activeSession && auditScopeVersion === activeScopeVersion) sizeAuditBusy.value = false
  }
}
watch([step, report, existing], ([current, outcome, previous]) => {
  if (current !== 'result' || (outcome === null && previous === null) || repoPath.value === null) return
  for (const [kind, text] of [['backup', copy.backup], ['force-push', copy.forcePushGuidance], ['finalize', copy.finalizeWarning]] as const) {
    messages.add({ key: `history-purge:${kind}:${repoPath.value}`,
      identity: { kind: 'history-purge', subject: `${repoPath.value}:${kind}` }, severity: 'warning', source: copy.title, text })
  }
}, { immediate: true })
watch(repoPath, path => {
  if (path !== null) messages.add({ key: `history-purge:rotation:${path}`, severity: 'warning',
    identity: { kind: 'history-purge', subject: `${path}:rotation` }, source: copy.title, text: copy.rotation })
}, { immediate: true })

function toggleAuditPath(path: string, checked: boolean): void {
  selectedAuditPaths.value = checked
    ? [...selectedAuditPaths.value, path]
    : selectedAuditPaths.value.filter(value => value !== path)
}

function addSelectedAuditPaths(): void {
  const selected = new Set(selectedAuditPaths.value)
  if (selected.size === 0 || readySizeAudit.value === null) return
  const available = new Set(readySizeAudit.value.blobs.map(blob => blob.path))
  purge.addAuditedPaths([...selected].filter(path => available.has(path)))
  selectedAuditPaths.value = []
}
</script>

<template>
  <GcModal :open="repoPath !== null" :title="copy.title" @close="purge.close()">
    <div class="flex w-gc-420 max-w-full flex-col gap-gc-12" data-ui="history-purge.wizard" :data-step="step">
      <GcSurface as="p" padding="sm" class="text-gc-12 text-tx2" data-ui="history-purge.rotation">
        <a :href="copy.providerGuidanceUrl" target="_blank" rel="noopener noreferrer" class="text-ac underline">{{ copy.providerGuidance }}</a>
      </GcSurface>
      <p v-if="purgeJob" role="status" data-ui="history-purge.progress" class="text-gc-12 text-tx2">
        {{ progress === null ? copy.working : copy.processing(progress.completedUnits, progress.totalUnits) }}
      </p>
      <p v-if="cancelling" role="status" class="text-gc-12 text-tx2">{{ copy.cancelling }}</p>
      <template v-if="step === 'paths'">
        <label class="flex flex-col gap-gc-4 text-gc-12">{{ copy.paths }}
          <GcTextarea v-model="pathsText" rows="4" data-ui="history-purge.paths" surface="raised" class="p-gc-8 font-mono text-gc-12" />
        </label>
        <section v-if="exactAuditPaths.length > 0" data-ui="history-purge.exact-paths" class="flex flex-col gap-gc-4 text-gc-12">
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.auditedPaths" />
          <div v-for="path in exactAuditPaths" :key="path" class="flex items-center justify-between gap-gc-6">
            <span class="min-w-0 break-all font-mono">{{ path }}</span>
            <GcButton size="sm" type="button" :aria-label="`${copy.removeAuditedPath}: ${path}`" class="shrink-0" @click="purge.removeAuditedPath(path)">{{ copy.removeAuditedPath }}</GcButton>
          </div>
        </section>
        <p class="text-gc-11 text-tx3">{{ copy.pathHelp }}</p>
        <GcButton size="sm" type="button" data-ui="history-purge.size-audit" :disabled="sizeAuditBusy" class="self-start" @click="loadSizeAudit">{{ copy.sizeAudit }}</GcButton>

        <section v-if="readySizeAudit" data-ui="history-purge.size-results" class="flex max-h-gc-320 flex-col gap-gc-6 overflow-y-auto text-gc-12">
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.sizeAuditTitle" />
          <GcEmptyState v-if="readySizeAudit.blobs.length === 0" icon="search" :line="copy.sizeAuditEmpty" />
          <p>{{ copy.sizeAuditEstimate(readySizeAudit.estimatedReclaimableBytes) }}</p>
          <label v-for="blob in readySizeAudit.blobs" :key="`${blob.path}:${blob.oid}`" class="flex gap-gc-6">
            <GcCheckbox :model-value="selectedAuditPaths.includes(blob.path)" :label="blob.path" data-ui="history-purge.size-select" @update:model-value="toggleAuditPath(blob.path, $event)" />
            <span class="min-w-0 break-all font-mono">{{ blob.path }}<br><span class="font-sans text-tx3">{{ copy.sizeAuditRow(blob.sizeBytes, blob.atHead, blob.retainedAtHead) }} · {{ copy.sizeAuditFirst }} {{ blob.firstCommit }} · {{ copy.sizeAuditLast }} {{ blob.lastCommit }}</span></span>
          </label>
          <GcButton size="sm" type="button" data-ui="history-purge.size-apply" :disabled="selectedAuditPaths.length === 0" class="self-start" @click="addSelectedAuditPaths">{{ copy.sizeAuditApply }}</GcButton>
        </section>
        <fieldset class="flex flex-col gap-gc-4 text-gc-12">
          <legend>{{ copy.refs }}</legend>
          <label><GcRadio :value="true" :checked="allRefs === true" @change="allRefs = true" /> {{ copy.allRefs }}</label>
          <label><GcRadio :value="false" :checked="allRefs === false" @change="allRefs = false" /> {{ copy.selectedRefs }}</label>
          <GcTextarea v-if="!allRefs" v-model="refsText" rows="3" data-ui="history-purge.refs" :aria-label="copy.selectedRefs" surface="raised" class="p-gc-8 font-mono text-gc-12" />
          <p v-if="!allRefs" class="text-gc-11 text-tx3">{{ copy.refHelp }}</p>
        </fieldset>
        <label class="flex flex-col gap-gc-4 text-gc-12">{{ copy.secrets }}
          <GcTextarea v-model="secretsText" rows="3" data-ui="history-purge.secrets" surface="raised" class="p-gc-8 font-mono text-gc-12" />
        </label>
        <p class="text-gc-11 text-tx3">{{ copy.secretHelp }}</p>
        <label class="text-gc-12"><GcCheckbox v-model="keepEmpty" :label="copy.keepEmpty" /> {{ copy.keepEmpty }}</label>
        <label class="text-gc-12"><GcCheckbox v-model="addToGitignore" :label="copy.addToGitignore" /> {{ copy.addToGitignore }}</label>
        <section v-if="purges.length > 0" class="flex flex-col gap-gc-4"><GcSectionHeader variant="eyebrow" as="h3" :title="copy.previous" />
          <GcListRow v-for="entry in purges" :key="entry.purgeId" density="compact" @click="purge.openExisting(entry.purgeId)"><template #title><span class="font-mono">{{ entry.purgeId }}</span></template></GcListRow>
        </section>
      </template>
      <template v-else-if="step === 'preview' || step === 'confirm'">
        <div v-if="activeReport" class="flex flex-col gap-gc-6 text-gc-12" data-ui="history-purge.report">
          <dl class="grid grid-cols-2 gap-gc-4">
            <dt>{{ copy.scanned }}</dt><dd>{{ activeReport.commitsScanned }}</dd>
            <dt>{{ copy.rewritten }}</dt><dd>{{ activeReport.commitsRewritten }}</dd>
            <dt>{{ copy.dropped }}</dt><dd>{{ activeReport.commitsDropped }}</dd>
            <dt>{{ copy.removed }}</dt><dd>{{ activeReport.blobsRemoved }}</dd>
            <dt>{{ copy.redacted }}</dt><dd>{{ activeReport.blobsRedacted }}</dd>
            <dt>{{ copy.signatures }}</dt><dd>{{ activeReport.signaturesDropped }}</dd>
          </dl>
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.affectedRefs" />
          <ul><li v-for="change in activeReport.refsUpdated" :key="change.refName" class="break-all font-mono">{{ change.refName }} → <GcOidToken :oid="change.newOid" mode="full" /></li></ul>
          <GcSectionHeader variant="eyebrow" as="h3" :title="copy.remotes" />
          <GcEmptyState v-if="activeReport.remotesContaining.length === 0" icon="remote" :line="copy.noRemotes" />
          <ul v-else><li v-for="remote in activeReport.remotesContaining" :key="remote.refName" class="break-all font-mono">{{ remote.refName }}</li></ul>
          <p>{{ copy.backup }}</p>
          <p>{{ copy.lfs }}</p>
        </div>
        <label v-if="step === 'confirm'" class="flex flex-col gap-gc-4 text-gc-12">{{ copy.repoName }}
          <span>{{ copy.confirmHint(repositoryName ?? '') }}</span>
          <GcTextInput v-model="confirmationName" data-ui="history-purge.confirm-name" autocomplete="off" surface="raised" class="p-gc-8" />
        </label>
      </template>
      <template v-else-if="report || existing">
        <p data-ui="history-purge.id">{{ copy.purgeId }}: <span class="font-mono">{{ report?.purgeId ?? existing?.purgeId }}</span></p>
        <GcSectionHeader variant="eyebrow" as="h3" :title="copy.affectedRefs" />
        <ul><li v-for="change in report?.refsUpdated ?? existing?.refs ?? []" :key="change.refName" class="break-all font-mono text-gc-11">{{ change.refName }}: {{ change.backupRef }}</li></ul>
        <GcSectionHeader variant="eyebrow" as="h3" :title="copy.forcePush" />
        <ul><li v-for="remote in report?.remotesContaining ?? []" :key="remote.refName">
          <GcButton size="sm" type="button" :disabled="pushedRefs.includes(remote.refName)" @click="selectedRemote = remote">{{ remote.remote }}/{{ remote.branch }}</GcButton>
        </li></ul>
        <div v-if="selectedRemote" class="flex flex-col gap-gc-6 rounded-gc-6 border border-bd p-gc-8">
          <p class="break-all font-mono text-gc-11">{{ selectedRemote.refName }}: <GcOidToken :oid="selectedRemote.oldRemoteOid" mode="full" /></p>
          <label><GcCheckbox v-model="remoteConfirmed" :label="copy.forcePushConfirm" /> {{ copy.forcePushConfirm }}</label>
          <GcButton size="sm" type="button" :disabled="!remoteConfirmed || pushPending" class="self-start" @click="pushRemote">{{ copy.forcePush }}</GcButton>
        </div>
        <GcSectionHeader variant="eyebrow" as="h3" :title="copy.finalize" />
        <label><GcCheckbox v-model="finalizeConfirmed" :label="copy.finalizeConfirm" data-ui="history-purge.finalize-confirm" /> {{ copy.finalizeConfirm }}</label>
      </template>
    </div>
    <template #actions>
      <template v-if="step === 'paths'">
        <GcButton size="sm" type="button" data-ui="history-purge.load-previous" @click="repoPath !== null && purge.list(repoPath)">{{ copy.loadPrevious }}</GcButton>
        <GcButton size="sm" type="button" variant="primary" data-ui="history-purge.preview" :disabled="!validInput || busy" @click="purge.preview()">{{ busy ? copy.working : copy.preview }}</GcButton>
      </template>
      <template v-else-if="step === 'preview' || step === 'confirm'">
        <GcButton size="sm" type="button" @click="back">{{ copy.back }}</GcButton>
        <GcButton size="sm" v-if="purgeJob" type="button" data-ui="history-purge.cancel" :disabled="cancelling" @click="purge.cancelPurge()">{{ copy.cancel }}</GcButton>
        <GcButton size="sm" v-if="step === 'preview'" type="button" variant="primary" data-ui="history-purge.continue" @click="purge.continueToConfirmation()">{{ copy.continue }}</GcButton>
        <GcButton size="sm" v-else type="button" variant="primary" data-ui="history-purge.run" :disabled="!canConfirm || busy" @click="purge.purge()">{{ busy ? copy.working : copy.run }}</GcButton>
      </template>
      <template v-else-if="report || existing">
        <GcButton size="sm" type="button" data-ui="history-purge.undo" :disabled="busy" @click="purge.undo()">{{ copy.undo }}</GcButton>
        <GcButton size="sm" type="button" variant="primary" data-ui="history-purge.finalize" :disabled="!finalizeConfirmed || busy" @click="purge.finalize()">{{ copy.finalize }}</GcButton>
      </template>
    </template>
  </GcModal>
</template>
