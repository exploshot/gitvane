<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import { unwrapIpc } from '@/api/ipcResult'
import GcIssueTrackerSettings from '@/components/organisms/GcIssueTrackerSettings.vue'
import GcRepositoryGrantsPanel from '@/components/organisms/GcRepositoryGrantsPanel.vue'
import GcRepositorySubmoduleSettings from '@/components/organisms/GcRepositorySubmoduleSettings.vue'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import { classifyRemoteProvider, remoteMatchesWebOrigin } from '@/composables/useRemoteProvider'
import { bootstrapProviderAccounts } from '@/composables/useProviderAccountsBootstrap'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { REPO_SETTINGS_TABS, WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import type { RepoSettingsTab } from '@/constants/repositoryWorkbench'
import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { ipcErrorCode, retryTransientRead } from '@/utils/ipcError'
import { useProvidersStore } from '@/stores/providers'
import { commands } from '@/api/ipcCommands'
import type {
  IpcError, SubmoduleEntry, SubmoduleInspection, SubmoduleIssue, SubmoduleTruncation, SubtreeEntry,
} from '@/types/generated/bindings'

const settingsTabs = REPO_SETTINGS_TABS.map(id => ({ id, label: copy[id] }))
const props = defineProps<{
  submodules: SubmoduleEntry[]
  submoduleState: SubmoduleLoadState
  submoduleError: IpcError | null
  submoduleIssues: SubmoduleIssue[]
  submoduleTruncation: SubmoduleTruncation | null
  selectedSubmodule: string | null
  submoduleEntry: SubmoduleEntry | null
  submoduleInspection: SubmoduleInspection | null
  submoduleInspectState: SubmoduleLoadState
  submoduleInspectError: IpcError | null
  submoduleIssuesFor: (path: string) => SubmoduleIssue[]
  submoduleOpenable: boolean
  submoduleActionPending: boolean
  submoduleActionError: IpcError | null
  subtrees: SubtreeEntry[]
  subtreeComplete?: boolean
  subtreeState: SubmoduleLoadState
  subtreeError: IpcError | null
  isSubtreePullPending: (prefix: string) => boolean
  isAddSubtreePending: boolean
}>()
const emit = defineEmits<{
  back: []
  selectSubmodule: [path: string]
  closeSubmodule: []
  retrySubmodule: []
  openSubmodule: [workdirPath: string]
  initSubmodule: []
  syncSubmoduleUrl: []
  updateSubmodule: []
  removeSubmodule: []
  pullSubtree: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
  addSubtree: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
  reloadSubmodules: []
}>()
const { repoPath, displayRepositoryPath, repositoryName, currentBranch, branchesLoaded, branchLoadError, loadState, remoteEntries, remoteEntriesLoaded, remoteEntriesError } = storeToRefs(useRepositoryStore())
const { accounts, accountsLoading, accountLoadDetails } = storeToRefs(useProvidersStore())
const backgroundTasks = useBackgroundTasksStore()
const tab = ref<RepoSettingsTab>('general')
const structuralMergeEnabled = ref<boolean | null>(null)
const structuralMergePending = ref(false)
const structuralMergeError = ref(false)
const osSandboxAgentsEnabled = ref<boolean | null>(null)
const osSandboxPending = ref(false)
const osSandboxError = ref(false)
const settingsReadPath = ref<string | null>(null)
const settingsReadFailure = ref<string | null>(null)
const settingsReadCode = ref<string | null>(null)
let settingsReadSequence = 0
useBackgroundStatusTask({ kind: 'component-progress', active: () => settingsReadPath.value !== null && settingsReadPath.value === repoPath.value,
  repoPath: () => repoPath.value, subject: () => copy.settings, identityKey: () => 'repository-settings-read',
  failure: () => settingsReadFailure.value, failureCode: () => settingsReadCode.value,
  retry: () => {
    const path = repoPath.value
    return { available: () => path !== null && repoPath.value === path,
      run: () => { if (path !== null) void loadStructuralMergeSetting(path) } }
  } })
async function loadStructuralMergeSetting(path: string | null): Promise<void> {
  const sequence = ++settingsReadSequence
  structuralMergeEnabled.value = null
  structuralMergeError.value = false
  osSandboxAgentsEnabled.value = null
  osSandboxError.value = false
  settingsReadFailure.value = null
  settingsReadCode.value = null
  settingsReadPath.value = path
  if (path === null) return
  try {
    const setting = unwrapIpc(await retryTransientRead(() => commands.getRepositorySettings(path)))
    if (repoPath.value === path && sequence === settingsReadSequence) {
      structuralMergeEnabled.value = setting.structuralMergeEnabled
      osSandboxAgentsEnabled.value = setting.osSandboxAgentsEnabled
    }
  } catch (reason: unknown) {
    if (repoPath.value === path && sequence === settingsReadSequence) {
      structuralMergeEnabled.value = null
      structuralMergeError.value = true
      osSandboxError.value = true
      settingsReadFailure.value = copy.structuralMergeFailed
      settingsReadCode.value = ipcErrorCode(reason) ?? null
    }
  } finally {
    if (sequence === settingsReadSequence) settingsReadPath.value = null
  }
}
async function toggleOsSandboxAgents(): Promise<void> {
  const path = repoPath.value
  if (path === null || osSandboxPending.value) return
  if (osSandboxAgentsEnabled.value === null) return
  osSandboxPending.value = true
  try {
    const setting = unwrapIpc(await retryTransientRead(() => commands.setOsSandboxAgentsEnabled(path, !osSandboxAgentsEnabled.value)))
    if (repoPath.value === path) {
      osSandboxAgentsEnabled.value = setting.osSandboxAgentsEnabled
      osSandboxError.value = false
      backgroundTasks.resolveFailure({ kind: 'component-progress', repoPath: path,
        subject: copy.agents, identityKey: 'os-sandbox-setting' })
    }
  } catch (reason: unknown) {
    if (repoPath.value === path) {
      osSandboxError.value = true
      backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: path,
        subject: copy.agents, identityKey: 'os-sandbox-setting' }, copy.osSandboxAgentsFailed,
      { available: () => repoPath.value === path && osSandboxAgentsEnabled.value !== null,
        run: () => { void toggleOsSandboxAgents() } }, true, ipcErrorCode(reason))
    }
  } finally {
    osSandboxPending.value = false
  }
}
async function toggleStructuralMergeSetting(): Promise<void> {
  const path = repoPath.value
  if (path === null || structuralMergePending.value) return
  if (structuralMergeEnabled.value === null) return
  structuralMergePending.value = true
  try {
    const setting = unwrapIpc(await retryTransientRead(() => commands.setRepositorySettings(path, !structuralMergeEnabled.value)))
    if (repoPath.value === path) {
      structuralMergeEnabled.value = setting.structuralMergeEnabled
      structuralMergeError.value = false
      backgroundTasks.resolveFailure({ kind: 'component-progress', repoPath: path,
        subject: copy.structuralMerge, identityKey: 'structural-merge-setting' })
    }
  } catch (reason: unknown) {
    if (repoPath.value === path) {
      structuralMergeError.value = true
      backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: path,
        subject: copy.structuralMerge, identityKey: 'structural-merge-setting' }, copy.structuralMergeFailed,
      { available: () => repoPath.value === path && structuralMergeEnabled.value !== null,
        run: () => { void toggleStructuralMergeSetting() } }, true, ipcErrorCode(reason))
    }
  } finally {
    structuralMergePending.value = false
  }
}
watch(repoPath, path => { void loadStructuralMergeSetting(path) }, { immediate: true })
useBackgroundStatusTask({ kind: 'component-progress', active: () => accountsLoading.value,
  repoPath: () => repoPath.value, subject: () => copy.providerLoading })
const remoteIntegrations = computed(() => remoteEntries.value.map(remote => {
  const provider = classifyRemoteProvider(remote.sanitizedUrl)
  const kind = provider.kind
  const matchingAccounts = provider.host === null ? [] : accounts.value.filter(account => {
    if (kind === 'github' && account.kind !== 'gitHub') return false
    if (kind === 'gitlab' && account.kind !== 'gitLab') return false
    return remoteMatchesWebOrigin(remote.sanitizedUrl, account.webOrigin)
  })
  const accountKind = matchingAccounts[0]?.kind
  const label = kind === 'github' || accountKind === 'gitHub' ? copy.providerGitHub
    : kind === 'gitlab' || accountKind === 'gitLab' ? copy.providerGitLab : null
  if (label === null) return { name: remote.name, status: copy.providerUnknown }
  let accountStatus: string
  if (accountsLoading.value) return { name: remote.name, status: label }
  if (accountLoadDetails.value !== null) accountStatus = label
  else if (matchingAccounts.length === 0) accountStatus = copy.providerNotConnected
  else accountStatus = copy.providerConnected(matchingAccounts.map(account => account.login).join(', '))
  return { name: remote.name, status: `${label} · ${accountStatus}` }
}))
watch(tab, selected => {
  if (selected === 'integrations') void bootstrapProviderAccounts()
})
</script>

<template>
  <section class="repo-settings" data-ui="repo.settings">
    <nav :aria-label="copy.settings">
      <GcButton data-ui="repo.settings.back" @click="emit('back')">← {{ copy.back }}</GcButton>
      <h1>{{ copy.settings }}</h1><p>{{ repositoryName }}</p>
      <GcTabs v-model="tab" :label="copy.settings" :tabs="settingsTabs" layout="stacked" />
    </nav>
    <div class="settings-content">
      <h2>{{ copy[tab] }}</h2>
      <GcRepositoryGrantsPanel v-if="tab === 'access'" />
      <p v-else-if="repoPath === null">{{ copy.noRepository }}</p>
      <dl v-else-if="tab === 'general'">
        <dt>{{ copy.path }}</dt><dd>{{ displayRepositoryPath }}</dd>
        <dt>{{ copy.branch }}</dt><dd>{{ loadState === 'error' || branchLoadError ? '' : !branchesLoaded ? '' : currentBranch?.name ?? copy.detached }}</dd>
        <dt>{{ copy.remotes }}</dt><dd>{{ loadState === 'error' || branchLoadError || remoteEntriesError ? '' : !remoteEntriesLoaded ? '' : remoteEntries.length ? remoteEntries.map(remote => remote.name).join(', ') : copy.noRemotes }}</dd>
        <dt>{{ copy.structuralMerge }}</dt><dd><GcButton v-if="structuralMergeEnabled !== null" type="button" data-ui="repo.settings.structural-merge" :aria-pressed="structuralMergeEnabled === true" :disabled="structuralMergePending || structuralMergeError" @click="toggleStructuralMergeSetting">{{ structuralMergeEnabled ? copy.structuralMergeEnabled : copy.structuralMergeDisabled }}</GcButton></dd>
      </dl>
      <template v-else-if="tab === 'integrations'">
        <div v-if="loadState === 'error' || branchLoadError || remoteEntriesError" />
        <div v-else-if="!remoteEntriesLoaded" />
        <p v-else-if="remoteIntegrations.length === 0">{{ copy.noRemotes }}</p>
        <dl v-else><template v-for="remote in remoteIntegrations" :key="remote.name"><dt data-ui="repo.settings.integration.name">{{ remote.name }}</dt><dd data-ui="repo.settings.integration.status">{{ remote.status }}</dd></template></dl>
        <GcIssueTrackerSettings />
      </template>
      <div v-else-if="tab === 'agents'">
        <p>{{ copy.osSandboxAgentsDescription }}</p>
        <GcButton v-if="osSandboxAgentsEnabled !== null" type="button" data-ui="repo.settings.os-sandbox-agents" :aria-pressed="osSandboxAgentsEnabled === true" :disabled="osSandboxPending || osSandboxError" @click="toggleOsSandboxAgents">{{ osSandboxAgentsEnabled ? copy.osSandboxAgentsEnabled : copy.osSandboxAgentsDisabled }}</GcButton>
      </div>
      <GcEmptyState v-else-if="tab === 'rules'" data-ui="repo.settings.rules.unavailable" role="status" icon="settings" :line="copy.rulesUnavailable" />
      <GcRepositorySubmoduleSettings
        v-else-if="tab === 'submodules'"
        :submodules="props.submodules" :submodule-state="submoduleState" :submodule-error="submoduleError"
        :submodule-issues="submoduleIssues" :submodule-truncation="submoduleTruncation"
        :selected-submodule="selectedSubmodule" :submodule-entry="submoduleEntry" :submodule-inspection="submoduleInspection"
        :submodule-inspect-state="submoduleInspectState" :submodule-inspect-error="submoduleInspectError"
        :submodule-issues-for="submoduleIssuesFor" :submodule-openable="submoduleOpenable"
        :submodule-action-pending="submoduleActionPending" :submodule-action-error="submoduleActionError"
        :repo-path="repoPath" :subtrees="subtrees" :subtree-complete="subtreeComplete" :subtree-state="subtreeState" :subtree-error="subtreeError"
        :is-subtree-pull-pending="isSubtreePullPending" :is-add-subtree-pending="isAddSubtreePending"
        @select-submodule="path => emit('selectSubmodule', path)" @close-submodule="emit('closeSubmodule')"
        @retry-submodule="emit('retrySubmodule')" @open-submodule="path => emit('openSubmodule', path)"
        @init-submodule="emit('initSubmodule')" @sync-submodule-url="emit('syncSubmoduleUrl')"
        @update-submodule="emit('updateSubmodule')" @remove-submodule="emit('removeSubmodule')"
        @pull-subtree="(prefix, remoteUrl, gitRef, squash) => emit('pullSubtree', prefix, remoteUrl, gitRef, squash)"
        @add-subtree="(prefix, remoteUrl, gitRef, squash) => emit('addSubtree', prefix, remoteUrl, gitRef, squash)"
        @reload-submodules="emit('reloadSubmodules')"
      />
    </div>
  </section>
</template>

<style scoped>
.repo-settings { display: flex; min-height: 0; flex: 1; overflow: auto; background: var(--gc-bg); font-size: var(--gc-size-13); }
nav { width: var(--gc-size-230); flex: none; padding: var(--gc-size-16); border-right: var(--gc-size-1) solid var(--gc-bd); }
nav > button { width: 100%; text-align: left; padding: var(--gc-size-8); border-radius: var(--gc-size-4); margin-bottom: var(--gc-size-18); }
nav > button:hover { background: var(--gc-acbg); }
h1 { margin: 0 var(--gc-size-8) var(--gc-size-4); font-size: var(--gc-size-14); }
nav p { margin: 0 var(--gc-size-8) var(--gc-size-22); color: var(--gc-tx2); }
.settings-content { padding: var(--gc-size-28); min-width: 0; max-width: var(--gc-size-850); }
h2 { font-size: var(--gc-size-19); margin-bottom: var(--gc-size-22); }
dl { display: grid; grid-template-columns: var(--gc-size-150) minmax(0,1fr); gap: var(--gc-size-18); margin-bottom: var(--gc-size-28); }
dt { color: var(--gc-tx2); } dd { overflow-wrap: anywhere; }
p { line-height: 1.7; color: var(--gc-tx2); }
@media(max-width:700px) { nav { width: var(--gc-size-180); } .settings-content { padding: var(--gc-size-16); } dl { grid-template-columns: 1fr; gap: var(--gc-size-10); } }
</style>
