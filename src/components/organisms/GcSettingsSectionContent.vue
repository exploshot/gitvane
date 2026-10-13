<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { storeToRefs } from 'pinia'
import { onBeforeUnmount, ref, watch } from 'vue'
import GcSettingsAccounts from '@/components/organisms/GcSettingsAccounts.vue'
import GcSettingsEngine from '@/components/organisms/GcSettingsEngine.vue'
import GcSettingsWorktrees from '@/components/organisms/GcSettingsWorktrees.vue'
import GcSettingsSigning from '@/components/organisms/GcSettingsSigning.vue'
import GcSettingsModelProviders from '@/components/organisms/GcSettingsModelProviders.vue'
import GcSettingsKeyboard from '@/components/organisms/GcSettingsKeyboard.vue'
import GcSettingsPerformance from '@/components/organisms/GcSettingsPerformance.vue'
import GcSettingsAgents from '@/components/organisms/GcSettingsAgents.vue'
import GcSettingsSandboxing from '@/components/organisms/GcSettingsSandboxing.vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcDiffLayoutSetting from '@/components/organisms/GcDiffLayoutSetting.vue'
import GcSegmentedControl from '@/components/atoms/GcSegmentedControl.vue'
import GcToggle from '@/components/atoms/GcToggle.vue'
import GcDependencySettings from '@/components/molecules/GcDependencySettings.vue'
import { DEPENDENCY_SETTINGS_SECTION } from '@/constants/dependencyInsights'
import { DIFF_LAYOUT_COPY } from '@/constants/diffLayout'
import { ACCENT_OPTIONS, CONTENT_WIDTH_OPTIONS, DEFAULT_UI_FONT_SIZE_PX, DENSITY_OPTIONS, INTERFACE_SCALE_STEP_PERCENT, MAX_INTERFACE_SCALE_PERCENT, MAX_UI_FONT_SIZE_PX, MIN_INTERFACE_SCALE_PERCENT, MIN_UI_FONT_SIZE_PX, SETTINGS_COPY, SETTINGS_DETAIL_COPY, SETTINGS_STORE_FIELDS, THEME_OPTIONS, UI_FONT_OFFSET_TOKEN, UI_FONT_SIZE_TOKEN } from '@/constants/settings'
import type { SettingsSection } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { applyInterfaceScale } from '@/composables/interfaceScale'

defineProps<{ section: SettingsSection }>()
const settings = useSettingsStore()
const pullRequests = usePullRequestDashboardStore()
const { store, application, busy, loaded, density, theme, accent, fontSizePx, interfaceScalePercent, contentWidth, restoreSessionOnLaunch } = storeToRefs(settings)
const previewFontSizePx = ref(fontSizePx.value)
const previewScalePercent = ref(interfaceScalePercent.value)

watch(fontSizePx, value => { previewFontSizePx.value = value })
watch(interfaceScalePercent, value => { previewScalePercent.value = value })

onBeforeUnmount(() => {
  if (typeof document === 'undefined') return
  document.documentElement.style.setProperty(UI_FONT_SIZE_TOKEN, `${fontSizePx.value}px`)
  document.documentElement.style.setProperty(UI_FONT_OFFSET_TOKEN, `${fontSizePx.value - DEFAULT_UI_FONT_SIZE_PX}px`)
  applyInterfaceScale(interfaceScalePercent.value)
})

function updateFontSize(event: Event): void {
  const target = event.target
  if (!(target instanceof HTMLInputElement)) return
  const value = Number(target.value)
  previewFontSizePx.value = value
  if (typeof document !== 'undefined') {
    document.documentElement.style.setProperty(UI_FONT_SIZE_TOKEN, `${value}px`)
    document.documentElement.style.setProperty(UI_FONT_OFFSET_TOKEN, `${value - DEFAULT_UI_FONT_SIZE_PX}px`)
  }
}

function saveFontSize(): void {
  void settings.setFontSizePx(previewFontSizePx.value)
}

function updateInterfaceScale(event: Event): void {
  const target = event.target
  if (!(target instanceof HTMLInputElement)) return
  previewScalePercent.value = Number(target.value)
  applyInterfaceScale(previewScalePercent.value)
}

function saveInterfaceScale(): void {
  void settings.setInterfaceScalePercent(previewScalePercent.value)
}
</script>

<template>
  <GcSettingsGroup v-if="section.id === 'general'" :title="SETTINGS_DETAIL_COPY.preferences">
    <GcSettingsRow :label="DIFF_LAYOUT_COPY.label" :description="DIFF_LAYOUT_COPY.hint">
      <GcDiffLayoutSetting :disabled="busy || !loaded" />
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.restoreSessionLabel" :description="SETTINGS_COPY.restoreSessionHint" control-id="restore-session">
      <GcToggle id="restore-session" :checked="restoreSessionOnLaunch" :disabled="busy || !loaded" @change="settings.setRestoreSessionOnLaunch($event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.prAutoSyncLabel" :description="SETTINGS_COPY.prAutoSyncHint" control-id="pr-auto-sync">
      <GcToggle id="pr-auto-sync" :checked="pullRequests.automaticSyncEnabled" @change="pullRequests.setAutomaticSyncEnabled($event)" />
    </GcSettingsRow>
  </GcSettingsGroup>
  <GcSettingsGroup v-else-if="section.id === 'appearance'" :title="SETTINGS_DETAIL_COPY.preferences">
    <GcSettingsRow :label="SETTINGS_COPY.densityLabel" :description="SETTINGS_COPY.densityHint">
      <GcSegmentedControl :model-value="density" :label="SETTINGS_COPY.densityLabel" :options="DENSITY_OPTIONS" :disabled="busy || !loaded" @update:model-value="settings.setDensity($event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.themeLabel" :description="SETTINGS_COPY.themeHint">
      <GcSegmentedControl :model-value="theme" :label="SETTINGS_COPY.themeLabel" :options="THEME_OPTIONS" :disabled="busy || !loaded" @update:model-value="settings.setTheme($event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.accentLabel" :description="SETTINGS_COPY.accentHint" v-slot="{ describedBy }">
      <div class="gc-settings-accent-options" role="group" :aria-label="SETTINGS_COPY.accentLabel">
        <GcButton unstyled v-for="option in ACCENT_OPTIONS" :key="option.value" :aria-pressed="accent === option.value" :aria-describedby="describedBy" :disabled="busy || !loaded" @click="settings.setAccent(option.value)"><span class="gc-settings-accent-swatch" :data-accent="option.value" aria-hidden="true" />{{ option.label }}</GcButton>
      </div>
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.fontSizeLabel" :description="SETTINGS_COPY.fontSizeHint" control-id="gc-ui-font-size">
      <GcTextInput id="gc-ui-font-size" class="gc-settings-font-size" type="range" :min="MIN_UI_FONT_SIZE_PX" :max="MAX_UI_FONT_SIZE_PX" :value="previewFontSizePx" :disabled="busy || !loaded" :aria-valuetext="`${previewFontSizePx} px`" @input="updateFontSize" @change="saveFontSize" />
      <span class="gc-settings-value">{{ previewFontSizePx }} px</span>
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.interfaceScaleLabel" :description="SETTINGS_COPY.interfaceScaleHint" control-id="gc-interface-scale">
      <GcTextInput id="gc-interface-scale" class="gc-settings-font-size" type="range" :min="MIN_INTERFACE_SCALE_PERCENT" :max="MAX_INTERFACE_SCALE_PERCENT" :step="INTERFACE_SCALE_STEP_PERCENT" :value="previewScalePercent" :disabled="busy || !loaded" :aria-valuetext="`${previewScalePercent}%`" @input="updateInterfaceScale" @change="saveInterfaceScale" />
      <span class="gc-settings-value">{{ previewScalePercent }}%</span>
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.contentWidthLabel" :description="SETTINGS_COPY.contentWidthHint">
      <GcSegmentedControl :model-value="contentWidth" :label="SETTINGS_COPY.contentWidthLabel" :options="CONTENT_WIDTH_OPTIONS" :disabled="busy || !loaded" @update:model-value="settings.setContentWidth($event)" />
    </GcSettingsRow>
    <div class="gc-settings-row">
      <div class="gc-settings-preview" data-settings-appearance-preview>
        <strong>{{ SETTINGS_COPY.previewTitle }}</strong>
        <p>{{ SETTINGS_COPY.previewText }}</p>
        <span class="gc-settings-preview-action">{{ SETTINGS_COPY.previewAction }}</span>
      </div>
    </div>
  </GcSettingsGroup>
  <GcSettingsKeyboard v-else-if="section.id === 'keyboard'" />
  <GcSettingsEngine v-else-if="section.id === 'engine'" />
  <GcSettingsSigning v-else-if="section.id === 'signing'" />
  <GcSettingsWorktrees v-else-if="section.id === 'worktrees'" />
  <GcSettingsAccounts v-else-if="section.id === 'accounts'" />
  <GcSettingsAgents v-else-if="section.id === 'agents'" />
  <GcSettingsModelProviders v-else-if="section.id === 'providers'" />
  <GcSettingsPerformance v-else-if="section.id === 'performance'" />
  <GcSettingsSandboxing v-else-if="section.id === 'sandboxing'" />
  <GcSettingsGroup v-else-if="section.id === 'storage'" :title="SETTINGS_DETAIL_COPY.storeGroup">
    <template v-if="store">
      <div v-for="field in SETTINGS_STORE_FIELDS" :key="field.key" class="gc-settings-row">
        <span class="gc-settings-label">{{ field.label }}</span>
        <span class="gc-settings-value">{{ store[field.key] }}</span>
      </div>
    </template>
    <div class="gc-settings-row">
      <GcButton size="compact" @click="settings.loadIdentities()">{{ SETTINGS_DETAIL_COPY.refresh }}</GcButton>
    </div>
  </GcSettingsGroup>
  <GcSettingsGroup v-else :title="SETTINGS_DETAIL_COPY.application">
    <template v-if="application">
      <div class="gc-settings-row"><span class="gc-settings-label">{{ SETTINGS_COPY.aboutName }}</span><span class="gc-settings-value">{{ application.name }}</span></div>
      <div class="gc-settings-row"><span class="gc-settings-label">{{ SETTINGS_COPY.aboutVersion }}</span><span class="gc-settings-value">{{ application.version }}</span></div>
    </template>
  </GcSettingsGroup>
  <GcDependencySettings v-if="section.id === DEPENDENCY_SETTINGS_SECTION"
    :enabled="settings.loaded && settings.settings.dependencyInsights.onlineScanEnabled && !settings.settings.dependencyInsights.offlineOnly"
    :disabled="!settings.loaded || settings.busy" @change="settings.setDependencyOnlineScan($event)" />
</template>
