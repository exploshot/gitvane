<script setup lang="ts">
import { computed } from 'vue'
import { storeToRefs } from 'pinia'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { PERFORMANCE_FIELDS } from '@/constants/performance'
import { ACCENT_OPTIONS, AGENT_CLI_LABELS, AGENT_NETWORK_LABELS, AGENT_SETTINGS_COPY, CONTENT_WIDTH_OPTIONS, DENSITY_OPTIONS, MODEL_PROVIDER_COPY, SANDBOX_FALLBACK_REASONS, SANDBOX_SETTINGS_COPY, SETTINGS_DETAIL_COPY, SETTINGS_ENGINE_COPY, SETTINGS_COPY, SIGNING_COPY, THEME_OPTIONS, WORKTREE_SETTINGS_EFFECT_COPY } from '@/constants/settings'
import { repositoryBranchLabel } from '@/composables/repositoryBranchLabel'
import { KEYBOARD_SHORTCUTS } from '@/constants/keyboardShortcuts'
import { PROVIDER_COPY } from '@/constants/providers'
import type { SettingsSection } from '@/constants/settings'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useSigningStore } from '@/stores/signing'
import { useModelProvidersStore } from '@/stores/modelProviders'
import { groupedNumericValue, numericDisplay } from '@/utils/settingsNumbers'
import type { NumericSettingUnit } from '@/utils/settingsNumbers'

defineProps<{ section: SettingsSection }>()
const { density, theme, accent, fontSizePx, contentWidth, restoreSessionOnLaunch, savedWorkspaceTabCount, store, application, loaded } = storeToRefs(useSettingsStore())
const repository = useRepositoryStore()
const signing = useSigningStore()
const worktreeSettings = computed(() => useSettingsStore().settings.worktrees)
const providers = useProvidersStore()
const modelProviders = useModelProvidersStore()
const settings = useSettingsStore()
const densityLabel = computed(() => DENSITY_OPTIONS.find(option => option.value === density.value)?.label)
const themeLabel = computed(() => THEME_OPTIONS.find(option => option.value === theme.value)?.label)
const accentLabel = computed(() => ACCENT_OPTIONS.find(option => option.value === accent.value)?.label)
const contentWidthLabel = computed(() => CONTENT_WIDTH_OPTIONS.find(option => option.value === contentWidth.value)?.label)
const branchLabel = computed(() => repositoryBranchLabel(
  repository.loadState === 'error' || repository.branchLoadError !== null,
  repository.branchesLoaded,
  repository.currentBranch?.name ?? null,
  { unavailable: '', loading: SETTINGS_ENGINE_COPY.branchLoading, detached: SETTINGS_ENGINE_COPY.detached },
))
const sessionEffect = computed(() => {
  if (!restoreSessionOnLaunch.value) return SETTINGS_DETAIL_COPY.sessionOffEffect
  if (savedWorkspaceTabCount.value === null) return ''
  return SETTINGS_DETAIL_COPY.sessionTabsEffect(savedWorkspaceTabCount.value)
})
const sandboxBackend = computed(() => {
  if (settings.agentStatus?.effectiveBackend === 'microVm') return SANDBOX_SETTINGS_COPY.microVm
  if (settings.agentStatus?.effectiveBackend === 'osSandbox') return SANDBOX_SETTINGS_COPY.osSandbox
  return SANDBOX_SETTINGS_COPY.unavailable
})
const sandboxReason = computed(() => {
  const reason = settings.agentStatus?.fallbackReason
  if (reason === null || reason === undefined) return null
  return SANDBOX_FALLBACK_REASONS[String(reason)] ?? String(reason)
})
const networkPolicy = computed(() => settings.agentStatus?.effectiveBackend === 'osSandbox'
  ? SANDBOX_SETTINGS_COPY.networkOff
  : AGENT_NETWORK_LABELS[settings.settings.sandboxing.networkPolicy])
function formatted(value: number, unit: NumericSettingUnit): string {
  const display = numericDisplay(value, unit)
  return `${groupedNumericValue(display.value)}${display.suffix ? ` ${display.suffix}` : ''}`
}
</script>

<template>
  <aside class="gc-settings-effect" :aria-label="SETTINGS_DETAIL_COPY.liveEffect" data-settings-live-effect>
    <h2 class="gc-settings-effect-heading">{{ SETTINGS_DETAIL_COPY.liveEffect }}</h2>
    <div class="gc-settings-effect-body">
      <section v-if="!loaded && (section.id === 'general' || section.id === 'appearance')" class="gc-settings-effect-card">
      </section>
      <section v-else-if="section.id === 'general'" class="gc-settings-effect-card">
        <h3>{{ SETTINGS_DETAIL_COPY.session }}</h3>
        <p class="gc-settings-effect-value">{{ restoreSessionOnLaunch ? SETTINGS_DETAIL_COPY.enabled : SETTINGS_DETAIL_COPY.disabled }}</p>
        <p class="gc-settings-description">{{ sessionEffect }}</p>
      </section>
      <section v-else-if="section.id === 'appearance'" class="gc-settings-effect-card">
        <h3>{{ SETTINGS_DETAIL_COPY.density }}</h3>
        <p class="gc-settings-effect-value">{{ densityLabel }}</p>
        <p class="gc-settings-description">{{ SETTINGS_DETAIL_COPY.densityEffect }}</p>
        <h3>{{ SETTINGS_DETAIL_COPY.theme }}</h3>
        <p class="gc-settings-effect-value">{{ themeLabel }}</p>
        <p class="gc-settings-description">{{ SETTINGS_DETAIL_COPY.themeEffect }}</p>
        <h3>{{ SETTINGS_DETAIL_COPY.accent }}</h3>
        <p class="gc-settings-effect-value">{{ accentLabel }}</p>
        <h3>{{ SETTINGS_DETAIL_COPY.fontSize }}</h3>
        <p class="gc-settings-effect-value">{{ fontSizePx }} px</p>
        <h3>{{ SETTINGS_DETAIL_COPY.contentWidth }}</h3>
        <p class="gc-settings-effect-value">{{ contentWidthLabel }}</p>
      </section>
      <section v-else-if="section.id === 'engine'" class="gc-settings-effect-card">
        <h3>{{ SETTINGS_ENGINE_COPY.repositoryGroup }}</h3>
        <template v-if="repository.repositoryName !== null">
          <p class="gc-settings-effect-value">{{ repository.repositoryName }}</p>
          <p v-if="repository.branchesLoaded || repository.loadState === 'error' || repository.branchLoadError !== null" class="font-mono text-tx2">{{ branchLabel }}</p>
          <p class="gc-settings-description">{{ SETTINGS_ENGINE_COPY.liveScope }}</p>
        </template>
        <p v-else class="gc-settings-description">{{ SETTINGS_ENGINE_COPY.liveNoRepository }}</p>
      </section>
      <section v-else-if="section.id === 'signing'" class="gc-settings-effect-card">
        <h3>{{ SIGNING_COPY.group }}</h3>
        <p class="gc-settings-effect-value">{{ signing.value?.global.format ?? SIGNING_COPY.unset }}</p>
        <p class="gc-settings-description">{{ SIGNING_COPY.commits }}: {{ signing.value?.global.commitSign ? SETTINGS_DETAIL_COPY.enabled : SETTINGS_DETAIL_COPY.disabled }}</p>
      </section>
      <section v-else-if="section.id === 'worktrees'" class="gc-settings-effect-card">
        <h3>{{ WORKTREE_SETTINGS_EFFECT_COPY.group }}</h3>
        <p class="gc-settings-description">{{ WORKTREE_SETTINGS_EFFECT_COPY.parent }}: {{ worktreeSettings.defaultParentTemplate || WORKTREE_SETTINGS_EFFECT_COPY.repositoryParent }}</p>
        <p class="gc-settings-description">{{ WORKTREE_SETTINGS_EFFECT_COPY.prefix }}: {{ worktreeSettings.branchPrefix || WORKTREE_SETTINGS_EFFECT_COPY.noPrefix }}</p>
        <p class="gc-settings-description">{{ WORKTREE_SETTINGS_EFFECT_COPY.prune }}: {{ worktreeSettings.pruneStaleOnOpen ? SETTINGS_DETAIL_COPY.enabled : SETTINGS_DETAIL_COPY.disabled }}</p>
      </section>
      <section v-else-if="section.id === 'accounts'" class="gc-settings-effect-card">
        <h3>{{ PROVIDER_COPY.title }}</h3>
        <p class="gc-settings-effect-value">{{ providers.accounts.length }}</p>
        <p class="gc-settings-description">{{ providers.accounts.length ? PROVIDER_COPY.account : PROVIDER_COPY.noAccounts }}</p>
      </section>
      <section v-else-if="section.id === 'providers'" class="gc-settings-effect-card">
        <h3>{{ MODEL_PROVIDER_COPY.capacity }}</h3>
        <template v-if="modelProviders.snapshot">
          <p class="gc-settings-effect-value">{{ modelProviders.snapshot.availableCapacity }}</p>
          <p class="gc-settings-description">{{ MODEL_PROVIDER_COPY.coolingCapacity }}: {{ modelProviders.snapshot.coolingCapacity }}</p>
        </template>
      </section>
      <section v-else-if="section.id === 'keyboard'" class="gc-settings-effect-card">
        <h3>{{ SETTINGS_DETAIL_COPY.shortcuts }}</h3>
        <p class="gc-settings-effect-value">{{ KEYBOARD_SHORTCUTS.length }}</p>
        <p class="gc-settings-description">{{ SETTINGS_DETAIL_COPY.keyboardEffect }}</p>
      </section>
      <section v-else-if="section.id === 'agents'" class="gc-settings-effect-card">
        <h3>{{ AGENT_SETTINGS_COPY.liveGroup }}</h3>
        <template v-if="loaded">
          <p class="gc-settings-description">{{ AGENT_SETTINGS_COPY.liveRole(AGENT_SETTINGS_COPY.reviewer, AGENT_CLI_LABELS[settings.settings.agents.reviewerCli]) }}</p>
          <p class="gc-settings-description">{{ AGENT_SETTINGS_COPY.liveRole(AGENT_SETTINGS_COPY.feature, AGENT_CLI_LABELS[settings.settings.agents.featureCli]) }}</p>
          <p class="gc-settings-description">{{ AGENT_SETTINGS_COPY.liveRole(AGENT_SETTINGS_COPY.conflict, AGENT_CLI_LABELS[settings.settings.agents.conflictCli]) }}</p>
          <h3 class="gc-settings-effect-subheading">{{ AGENT_SETTINGS_COPY.liveConcurrency }}</h3>
          <p class="gc-settings-effect-value">{{ settings.settings.agents.maxConcurrentAgents }}</p>
        </template>
      </section>
      <section v-else-if="section.id === 'sandboxing'" class="gc-settings-effect-card">
        <h3>{{ SANDBOX_SETTINGS_COPY.liveGroup }}</h3>
        <GcStatusPill :tone="sandboxBackend === SANDBOX_SETTINGS_COPY.unavailable ? 'neutral' : 'passed'" :label="sandboxBackend" />
        <p v-if="sandboxReason" class="gc-settings-description">{{ sandboxReason }}</p>
        <template v-if="loaded">
          <h3 class="gc-settings-effect-subheading">{{ SANDBOX_SETTINGS_COPY.liveNetwork }}</h3>
          <p class="gc-settings-description">{{ networkPolicy }}</p>
          <h3 class="gc-settings-effect-subheading">{{ SANDBOX_SETTINGS_COPY.liveLimits }}</h3>
          <p class="gc-settings-description">{{ SANDBOX_SETTINGS_COPY.liveLimit(SANDBOX_SETTINGS_COPY.cpu, formatted(settings.settings.sandboxing.cpuCount, 'cores')) }}</p>
          <p class="gc-settings-description">{{ SANDBOX_SETTINGS_COPY.liveLimit(SANDBOX_SETTINGS_COPY.memory, formatted(settings.settings.sandboxing.memoryBytes, 'bytes')) }}</p>
          <p class="gc-settings-description">{{ SANDBOX_SETTINGS_COPY.liveLimit(SANDBOX_SETTINGS_COPY.runtime, formatted(settings.settings.sandboxing.runtimeSeconds, 'seconds')) }}</p>
          <p class="gc-settings-description">{{ SANDBOX_SETTINGS_COPY.liveLimit(SANDBOX_SETTINGS_COPY.output, formatted(settings.settings.sandboxing.outputBytes, 'bytes')) }}</p>
        </template>
      </section>
      <section v-else-if="section.id === 'performance'" class="gc-settings-effect-card">
        <h3>{{ SETTINGS_DETAIL_COPY.performanceEffect }}</h3>
        <dl v-if="loaded">
          <template v-for="field in PERFORMANCE_FIELDS" :key="field.key">
            <dt>{{ field.label }}</dt>
            <dd>{{ formatted(settings.settings.performance[field.key], field.unit) }}</dd>
          </template>
        </dl>
      </section>
      <template v-else-if="section.id === 'storage'">
        <section class="gc-settings-effect-card">
          <h3>{{ SETTINGS_DETAIL_COPY.storeRecords }}</h3>
          <dl v-if="store">
            <dt>{{ SETTINGS_COPY.storeGraphRows }}</dt><dd>{{ store.commitGraphCacheRows }}</dd>
            <dt>{{ SETTINGS_COPY.storeViewRows }}</dt><dd>{{ store.worktreeViewStateRows }}</dd>
            <dt>{{ SETTINGS_COPY.storeSettingsRows }}</dt><dd>{{ store.appSettingsRows }}</dd>
            <dt>{{ SETTINGS_COPY.storeSessionRows }}</dt><dd>{{ store.workspaceSessionRows }}</dd>
          </dl>
          <p class="gc-settings-description">{{ SETTINGS_DETAIL_COPY.storeSnapshot }}</p>
        </section>
        <section class="gc-settings-effect-card">
          <h3>{{ SETTINGS_DETAIL_COPY.disk }}</h3>
          <p class="gc-settings-description">{{ SETTINGS_DETAIL_COPY.diskReason }}</p>
        </section>
      </template>
      <section v-else-if="section.id === 'about'" class="gc-settings-effect-card">
        <h3>{{ SETTINGS_DETAIL_COPY.application }}</h3>
        <template v-if="application">
          <p class="gc-settings-effect-value">{{ application.name }}</p>
          <p class="font-mono text-tx2">{{ application.version }}</p>
        </template>
      </section>
    </div>
  </aside>
</template>
