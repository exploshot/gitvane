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
import { HISTORY_PURGE_COPY as copy } from '@/constants/historyPurge'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import type { RemoteRef } from '@/types/generated/bindings'

const purge = useHistoryPurgeStore()
const { sessionId, repoPath, step, pathsText, exactAuditPaths, refsText, allRefs, secretsText, keepEmpty, addToGitignore,
  confirmationName, finalizeConfirmed, busy, previewReport, report, repositoryName,
  canConfirm, validInput, purges, existing, purgeJob, pushedRefs, pushPending, sizeAudit, sizeAuditBusy } = storeToRefs(purge)
const selectedRemote = ref<RemoteRef | null>(null)
const remoteConfirmed = ref(false)
const selectedAuditPaths = ref<string[]>([])
const activeReport = computed(() => step.value === 'result' ? report.value : previewReport.value)
const readySizeAudit = computed(() => {
  const outcome = sizeAudit.value
  return outcome?.status === 'ready' ? outcome.data : null
})
watch(sessionId, () => {
  selectedRemote.value = null
  remoteConfirmed.value = false
  selectedAuditPaths.value = []
})
watch([allRefs, refsText], () => {
  selectedAuditPaths.value = []
}, { flush: 'sync' })
watch(selectedRemote, () => { remoteConfirmed.value = false })

async function pushRemote(): Promise<void> {
  const remote = selectedRemote.value
  if (remote !== null && remoteConfirmed.value && await purge.pushRemote(remote)) selectedRemote.value = null
}

function back(): void {
  if (step.value === 'confirm') step.value = 'preview'
  else if (step.value === 'preview') step.value = 'paths'
}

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
        <GcButton size="sm" type="button" data-ui="history-purge.size-audit" :disabled="sizeAuditBusy" class="self-start" @click="purge.loadSizeAudit()">{{ copy.sizeAudit }}</GcButton>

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
          <GcListRow :full-title="entry.purgeId" v-for="entry in purges" :key="entry.purgeId" density="compact" @click="purge.openExisting(entry.purgeId)"><template #title><span class="font-mono">{{ entry.purgeId }}</span></template></GcListRow>
        </section>
      </template>
      <template v-else-if="step === 'preview' || step === 'confirm'">
        <p v-if="purgeJob !== null" data-ui="history-purge.running-background">{{ copy.runningInBackground }}</p>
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
        <GcButton v-if="purgeJob === null" size="sm" type="button" @click="back">{{ copy.back }}</GcButton>
        <GcButton size="sm" v-if="step === 'preview'" type="button" variant="primary" data-ui="history-purge.continue" @click="purge.continueToConfirmation()">{{ copy.continue }}</GcButton>
        <GcButton size="sm" v-else-if="purgeJob === null" type="button" variant="primary" data-ui="history-purge.run" :disabled="!canConfirm || busy" @click="purge.purge()">{{ busy ? copy.working : copy.run }}</GcButton>
      </template>
      <template v-else-if="report || existing">
        <GcButton size="sm" type="button" data-ui="history-purge.undo" :disabled="busy" @click="purge.undo()">{{ copy.undo }}</GcButton>
        <GcButton size="sm" type="button" variant="primary" data-ui="history-purge.finalize" :disabled="!finalizeConfirmed || busy" @click="purge.finalize()">{{ copy.finalize }}</GcButton>
      </template>
    </template>
  </GcModal>
</template>
