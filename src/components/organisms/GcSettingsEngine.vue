<script setup lang="ts">
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { computed, onMounted, ref, watch } from 'vue'

import GcSettingsCheckbox from '@/components/atoms/GcSettingsCheckbox.vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsSelect from '@/components/atoms/GcSettingsSelect.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcRemoteDeploymentConsentPanel from '@/components/organisms/GcRemoteDeploymentConsentPanel.vue'
import { repositoryBranchLabel } from '@/composables/repositoryBranchLabel'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useRepositoryCommands } from '@/composables/useRepositoryCommands'
import { REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY } from '@/constants/remoteDeploymentConsent'
import { BRANCH_INTEGRATION_COPY, BRANCH_INTEGRATION_OPTIONS, ENGINE_FETCH_DEFAULTS, SETTINGS_ENGINE_COPY as copy } from '@/constants/settings'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import type { BranchIntegrationDefault } from '@/types/generated/bindings'

const repository = useRepositoryStore()
const settings = useSettingsStore()
const actions = useRepositoryCommands()
const { busy, pending, error, remotes, remotesLoading, remotesLoaded, fetchOutcome, pushOutcome, pushWarnings } = actions
useBackgroundStatusTask({ kind: 'component-progress', active: () => remotesLoading.value,
  repoPath: () => repository.repoPath, subject: () => copy.loading,
  failure: () => error.value })
const selected = ref('')
const prune = ref<boolean>(ENGINE_FETCH_DEFAULTS.prune)
const downloadTags = ref<boolean>(ENGINE_FETCH_DEFAULTS.downloadTags)

const branchName = computed(() => repository.currentBranch?.name ?? null)
const branchLabel = computed(() => repositoryBranchLabel(
  repository.loadState === 'error' || repository.branchLoadError !== null,
  repository.branchesLoaded,
  branchName.value,
  { unavailable: copy.repositoryUnavailable, loading: copy.branchLoading, detached: copy.detached },
))
const remotesUnavailable = computed(() => repository.loadState === 'error' || repository.branchLoadError !== null || repository.remoteEntriesError !== null)
const remotesRetryable = computed(() => remotesUnavailable.value || (error.value !== null && !remotesLoaded.value && !remotesLoading.value))
const options = computed(() => [
  { value: '', label: copy.chooseRemote, disabled: true },
  ...remotes.value.map(entry => ({ value: entry.name, label: `${entry.name} · ${entry.sanitizedUrl}` })),
])
const chosen = computed(() => remotes.value.some(entry => entry.name === selected.value))
const blocked = computed(() => busy.value || remotesLoading.value || !chosen.value)
const integrationDefault = computed({
  get: () => settings.settings.branchIntegration.defaultOperation,
  set: (value: BranchIntegrationDefault) => { void settings.setBranchIntegrationDefault(value) },
})
const showChoiceMenu = computed({
  get: () => settings.settings.branchIntegration.showChoiceMenu,
  set: (value: boolean) => { void settings.setBranchIntegrationChoiceMenu(value) },
})

async function load(): Promise<void> {
  if (pending.value) return
  await actions.loadRemotes()
  if (selected.value === '' && remotes.value.length === 1) selected.value = remotes.value[0]!.name
}
async function runFetch(): Promise<void> {
  if (!chosen.value) return
  await actions.fetch(selected.value, prune.value, downloadTags.value)
}
async function runPush(): Promise<void> {
  if (!chosen.value || branchName.value === null) return
  await actions.push(selected.value)
}

onMounted(() => { void load() })
watch([() => repository.repoPath, () => repository.activeTabId, () => repository.loadGeneration], () => {
  selected.value = ''
  prune.value = ENGINE_FETCH_DEFAULTS.prune
  downloadTags.value = ENGINE_FETCH_DEFAULTS.downloadTags
  void load()
})
</script>

<template>
  <GcSettingsGroup :title="BRANCH_INTEGRATION_COPY.group">
    <GcSettingsRow :label="BRANCH_INTEGRATION_COPY.defaultOperation">
      <GcSettingsSelect v-model="integrationDefault" :label="BRANCH_INTEGRATION_COPY.defaultOperation" :options="BRANCH_INTEGRATION_OPTIONS" :disabled="settings.busy || !settings.loaded" data-settings-integration-default />
    </GcSettingsRow>
    <GcSettingsRow :label="BRANCH_INTEGRATION_COPY.choiceMenu" :description="BRANCH_INTEGRATION_COPY.choiceHint">
      <GcSettingsCheckbox v-model="showChoiceMenu" :label="BRANCH_INTEGRATION_COPY.choiceMenu" :disabled="settings.busy || !settings.loaded" data-settings-integration-menu />
    </GcSettingsRow>
  </GcSettingsGroup>
  <GcSettingsGroup :title="REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.heading">
    <GcRemoteDeploymentConsentPanel />
  </GcSettingsGroup>
  <template v-if="repository.repoPath === null">
    <GcSettingsGroup :title="copy.repositoryGroup">
      <GcSettingsRow :label="copy.noRepository" :description="copy.noRepositoryHint" disabled />
    </GcSettingsGroup>
  </template>
  <template v-else>
    <GcSettingsGroup :title="copy.repositoryGroup">
      <div class="gc-settings-row">
        <span class="gc-settings-label">{{ copy.repository }}</span>
        <span class="gc-settings-value" data-settings-engine-repository>{{ repository.repositoryName }}</span>
      </div>
      <div class="gc-settings-row">
        <span class="gc-settings-label">{{ copy.path }}</span>
        <span class="gc-settings-value">{{ repository.displayRepositoryPath }}</span>
      </div>
      <div class="gc-settings-row">
        <span class="gc-settings-label">{{ copy.branch }}</span>
        <span v-if="repository.branchesLoaded || repository.loadState === 'error' || repository.branchLoadError !== null" class="gc-settings-value" data-settings-engine-branch>{{ branchLabel }}</span>
      </div>
    </GcSettingsGroup>
    <GcSettingsGroup :title="copy.remotesGroup">
      <p v-if="remotesUnavailable" class="gc-settings-row gc-settings-description" role="status">{{ copy.repositoryUnavailable }}</p>
      <div v-for="entry in remotes" :key="entry.name" class="gc-settings-row" data-settings-engine-remote>
        <span class="gc-settings-label">{{ entry.name }}</span>
        <span class="gc-settings-value">{{ entry.sanitizedUrl }}</span>
      </div>
      <GcSettingsRow v-if="remotes.length" :label="copy.remote">
        <GcSettingsSelect v-model="selected" :label="copy.remote" :options="options" :disabled="pending || remotesLoading" />
      </GcSettingsRow>
      <GcSettingsRow v-if="!remotesUnavailable && remotesLoaded && !remotesLoading && !error && !remotes.length" :label="copy.noRemotes" :description="copy.noRemotesHint" />
      <div v-if="remotesRetryable" class="gc-settings-row">
        <button type="button" class="gc-settings-button" data-settings-engine-retry :disabled="pending || remotesLoading" @click="load">{{ copy.retry }}</button>
      </div>
    </GcSettingsGroup>
    <GcSettingsGroup :title="copy.operationGroup">
      <GcSettingsRow :label="copy.prune" :description="copy.optionsNote">
        <GcSettingsCheckbox v-model="prune" :label="copy.prune" :disabled="pending" data-settings-engine-prune />
      </GcSettingsRow>
      <GcSettingsRow :label="copy.tags">
        <GcSettingsCheckbox v-model="downloadTags" :label="copy.tags" :disabled="pending" data-settings-engine-tags />
      </GcSettingsRow>
      <div class="gc-settings-row">
        <button type="button" class="gc-settings-button" data-settings-engine-fetch :disabled="blocked" @click="runFetch">{{ copy.fetch }}</button>
      </div>
      <GcSettingsRow :label="copy.push" :description="branchName === null && repository.branchesLoaded && !remotesUnavailable ? copy.detachedHint : copy.pushHint">
        <button type="button" class="gc-settings-button" data-settings-engine-push :disabled="blocked || branchName === null" @click="runPush">{{ copy.push }}</button>
      </GcSettingsRow>
      <p v-if="error && remotesRetryable" class="gc-settings-row gc-settings-description" role="alert">{{ error }}</p>
      <GcMessageRelay v-else-if="error" :message="error" />
    </GcSettingsGroup>
    <GcSettingsGroup v-if="fetchOutcome" :title="copy.fetchResult">
      <div class="gc-settings-row"><span class="gc-settings-label">{{ copy.remote }}</span><span class="gc-settings-value" data-settings-engine-fetched-remote>{{ fetchOutcome.remoteName }}</span></div>
      <div v-for="update in fetchOutcome.updates" :key="update.refName" class="gc-settings-row" data-settings-engine-update>
        <span class="gc-settings-label">{{ update.refName }}</span>
        <span class="gc-settings-value">{{ copy.refFrom }} {{ update.oldOid }} {{ copy.refTo }} {{ update.newOid }}</span>
      </div>
      <p v-if="!fetchOutcome.updates.length" class="gc-settings-row gc-settings-description">{{ copy.fetchNoUpdates }}</p>
    </GcSettingsGroup>
    <GcSettingsGroup v-if="pushOutcome" :title="copy.pushResult">
      <div class="gc-settings-row">
        <span class="gc-settings-label">{{ pushOutcome.branchName }}</span>
        <span class="gc-settings-value">{{ pushOutcome.remoteName }}</span>
      </div>
      <div class="gc-settings-row">
        <span class="gc-settings-label">{{ copy.localOid }}</span>
        <span class="gc-settings-value" data-settings-engine-local-oid>{{ pushOutcome.localOid }}</span>
      </div>
      <div class="gc-settings-row">
        <span class="gc-settings-label">{{ copy.advertisedOid }}</span>
        <span class="gc-settings-value" data-settings-engine-advertised-oid>{{ pushOutcome.advertisedRemoteOid ?? copy.advertisedUnknown }}</span>
      </div>
      <p v-for="warning in pushWarnings" :key="warning" class="gc-settings-row gc-settings-description" data-settings-engine-push-warning>{{ warning }}</p>
    </GcSettingsGroup>
  </template>
</template>
