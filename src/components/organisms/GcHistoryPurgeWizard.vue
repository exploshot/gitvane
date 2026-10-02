<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import GcModal from '@/components/atoms/GcModal.vue'
import { HISTORY_PURGE_COPY as copy } from '@/constants/historyPurge'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import { commands } from '@/types/generated/bindings'
import type { RemoteRef } from '@/types/generated/bindings'
import { toIpcError } from '@/utils/ipcError'

const purge = useHistoryPurgeStore()
const { sessionId, repoPath, step, pathsText, refsText, allRefs, secretsText, keepEmpty, addToGitignore,
  confirmationName, finalizeConfirmed, busy, purgeJob, progress, cancelling, error, previewReport, report, repositoryName,
  canConfirm, validInput, purges, existing } = storeToRefs(purge)
const selectedRemote = ref<RemoteRef | null>(null)
const remoteConfirmed = ref(false)
const pushPending = ref(false)
const pushError = ref<string | null>(null)
const pushedRefs = ref<string[]>([])
const activeReport = computed(() => step.value === 'result' ? report.value : previewReport.value)

watch(sessionId, () => {
  selectedRemote.value = null
  remoteConfirmed.value = false
  pushedRefs.value = []
  pushError.value = null
  pushPending.value = false
})
watch(selectedRemote, () => { remoteConfirmed.value = false; pushError.value = null })

async function pushRemote(): Promise<void> {
  const path = repoPath.value
  const remote = selectedRemote.value
  if (path === null || remote === null || !remoteConfirmed.value || pushPending.value) return
  const activeSession = sessionId.value
  pushPending.value = true
  pushError.value = null
  try {
    const result = await commands.pushRefspec(path, {
      remoteName: remote.remote, sourceBranch: remote.branch, destinationBranch: remote.branch,
      expectedRemoteOid: remote.oldRemoteOid,
    })
    if (sessionId.value !== activeSession) return
    if (result.status === 'error') { pushError.value = result.error.message; return }
    pushedRefs.value = [...pushedRefs.value, remote.refName]
    selectedRemote.value = null
  } catch (reason: unknown) {
    if (sessionId.value === activeSession) pushError.value = toIpcError(reason, copy.failed).message
  } finally {
    if (sessionId.value === activeSession) pushPending.value = false
  }
}

function back(): void {
  if (step.value === 'confirm') step.value = 'preview'
  else if (step.value === 'preview') step.value = 'paths'
}
</script>

<template>
  <GcModal :open="repoPath !== null" :title="copy.title" @close="purge.close()">
    <div class="flex w-gc-420 max-w-full flex-col gap-gc-12" data-ui="history-purge.wizard" :data-step="step">
      <p class="rounded-gc-6 border border-bd bg-elev p-gc-9 text-gc-12 text-tx2" data-ui="history-purge.rotation">
        {{ copy.rotation }}
        <a :href="copy.providerGuidanceUrl" target="_blank" rel="noopener noreferrer" class="text-ac underline">{{ copy.providerGuidance }}</a>
      </p>
      <p v-if="error" role="alert" class="text-gc-12 text-red">{{ error.message }}</p>
      <p v-if="purgeJob" role="status" data-ui="history-purge.progress" class="text-gc-12 text-tx2">
        {{ progress === null ? copy.working : copy.processing(progress.completedUnits, progress.totalUnits) }}
      </p>
      <p v-if="cancelling" role="status" class="text-gc-12 text-tx2">{{ copy.cancelling }}</p>
      <template v-if="step === 'paths'">
        <label class="flex flex-col gap-gc-4 text-gc-12">{{ copy.paths }}
          <textarea v-model="pathsText" rows="4" data-ui="history-purge.paths" class="rounded-gc-6 border border-bd bg-elev p-gc-8 font-mono text-gc-12" />
        </label>
        <p class="text-gc-11 text-tx3">{{ copy.pathHelp }}</p>
        <fieldset class="flex flex-col gap-gc-4 text-gc-12">
          <legend>{{ copy.refs }}</legend>
          <label><input v-model="allRefs" type="radio" :value="true"> {{ copy.allRefs }}</label>
          <label><input v-model="allRefs" type="radio" :value="false"> {{ copy.selectedRefs }}</label>
          <textarea v-if="!allRefs" v-model="refsText" rows="3" data-ui="history-purge.refs" :aria-label="copy.selectedRefs" class="rounded-gc-6 border border-bd bg-elev p-gc-8 font-mono text-gc-12" />
          <p v-if="!allRefs" class="text-gc-11 text-tx3">{{ copy.refHelp }}</p>
        </fieldset>
        <label class="flex flex-col gap-gc-4 text-gc-12">{{ copy.secrets }}
          <textarea v-model="secretsText" rows="3" data-ui="history-purge.secrets" class="rounded-gc-6 border border-bd bg-elev p-gc-8 font-mono text-gc-12" />
        </label>
        <p class="text-gc-11 text-tx3">{{ copy.secretHelp }}</p>
        <label class="text-gc-12"><input v-model="keepEmpty" type="checkbox"> {{ copy.keepEmpty }}</label>
        <label class="text-gc-12"><input v-model="addToGitignore" type="checkbox"> {{ copy.addToGitignore }}</label>
        <button type="button" data-ui="history-purge.preview" :disabled="!validInput || busy" class="self-end rounded-gc-6 border border-bd px-gc-12 py-gc-6" @click="purge.preview()">{{ busy ? copy.working : copy.preview }}</button>
        <button type="button" data-ui="history-purge.load-previous" class="self-start rounded-gc-6 border border-bd px-gc-12 py-gc-6" @click="repoPath !== null && purge.list(repoPath)">{{ copy.loadPrevious }}</button>
        <section v-if="purges.length > 0" class="flex flex-col gap-gc-4"><h3>{{ copy.previous }}</h3>
          <button v-for="entry in purges" :key="entry.purgeId" type="button" class="self-start rounded-gc-6 border border-bd px-gc-8 py-gc-4 font-mono" @click="purge.openExisting(entry.purgeId)">{{ entry.purgeId }}</button>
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
          <h3 class="font-semibold">{{ copy.affectedRefs }}</h3>
          <ul><li v-for="change in activeReport.refsUpdated" :key="change.refName" class="break-all font-mono">{{ change.refName }} → {{ change.newOid }}</li></ul>
          <h3 class="font-semibold">{{ copy.remotes }}</h3>
          <p v-if="activeReport.remotesContaining.length === 0">{{ copy.noRemotes }}</p>
          <ul v-else><li v-for="remote in activeReport.remotesContaining" :key="remote.refName" class="break-all font-mono">{{ remote.refName }}</li></ul>
          <p>{{ copy.backup }}</p>
          <p>{{ copy.lfs }}</p>
        </div>
        <label v-if="step === 'confirm'" class="flex flex-col gap-gc-4 text-gc-12">{{ copy.repoName }}
          <span>{{ copy.confirmHint(repositoryName ?? '') }}</span>
          <input v-model="confirmationName" data-ui="history-purge.confirm-name" autocomplete="off" class="rounded-gc-6 border border-bd bg-elev p-gc-8">
        </label>
        <div class="flex justify-end gap-gc-8">
          <button type="button" class="rounded-gc-6 border border-bd px-gc-12 py-gc-6" @click="back">{{ copy.back }}</button>
          <button v-if="step === 'preview'" type="button" data-ui="history-purge.continue" class="rounded-gc-6 border border-bd px-gc-12 py-gc-6" @click="purge.continueToConfirmation()">{{ copy.continue }}</button>
          <button v-else type="button" data-ui="history-purge.run" :disabled="!canConfirm || busy" class="rounded-gc-6 border border-bd px-gc-12 py-gc-6" @click="purge.purge()">{{ busy ? copy.working : copy.run }}</button>
          <button v-if="purgeJob" type="button" data-ui="history-purge.cancel" :disabled="cancelling" class="rounded-gc-6 border border-bd px-gc-12 py-gc-6" @click="purge.cancelPurge()">{{ copy.cancel }}</button>
        </div>
      </template>
      <template v-else-if="report || existing">
        <p data-ui="history-purge.id">{{ copy.purgeId }}: <span class="font-mono">{{ report?.purgeId ?? existing?.purgeId }}</span></p>
        <p>{{ copy.backup }}</p>
        <h3 class="font-semibold">{{ copy.affectedRefs }}</h3>
        <ul><li v-for="change in report?.refsUpdated ?? existing?.refs ?? []" :key="change.refName" class="break-all font-mono text-gc-11">{{ change.refName }}: {{ change.backupRef }}</li></ul>
        <button type="button" data-ui="history-purge.undo" :disabled="busy" class="self-start rounded-gc-6 border border-bd px-gc-12 py-gc-6" @click="purge.undo()">{{ copy.undo }}</button>
        <h3 class="font-semibold">{{ copy.forcePush }}</h3>
        <p>{{ copy.forcePushGuidance }}</p>
        <ul><li v-for="remote in report?.remotesContaining ?? []" :key="remote.refName">
          <button type="button" :disabled="pushedRefs.includes(remote.refName)" class="rounded-gc-6 border border-bd px-gc-8 py-gc-4" @click="selectedRemote = remote">{{ remote.remote }}/{{ remote.branch }}</button>
        </li></ul>
        <div v-if="selectedRemote" class="flex flex-col gap-gc-6 rounded-gc-6 border border-bd p-gc-8">
          <p class="break-all font-mono text-gc-11">{{ selectedRemote.refName }}: {{ selectedRemote.oldRemoteOid }}</p>
          <label><input v-model="remoteConfirmed" type="checkbox"> {{ copy.forcePushConfirm }}</label>
          <button type="button" :disabled="!remoteConfirmed || pushPending" class="self-start rounded-gc-6 border border-bd px-gc-8 py-gc-4" @click="pushRemote">{{ copy.forcePush }}</button>
        </div>
        <p v-if="pushError" role="alert" class="text-red">{{ pushError }}</p>
        <h3 class="font-semibold">{{ copy.finalize }}</h3>
        <p>{{ copy.finalizeWarning }}</p>
        <label><input v-model="finalizeConfirmed" type="checkbox" data-ui="history-purge.finalize-confirm"> {{ copy.finalizeConfirm }}</label>
        <button type="button" data-ui="history-purge.finalize" :disabled="!finalizeConfirmed || busy" class="self-start rounded-gc-6 border border-bd px-gc-12 py-gc-6" @click="purge.finalize()">{{ copy.finalize }}</button>
      </template>
    </div>
  </GcModal>
</template>
