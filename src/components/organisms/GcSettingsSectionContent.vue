<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { onBeforeUnmount, ref, watch } from 'vue'
import GcSettingsAccounts from '@/components/organisms/GcSettingsAccounts.vue'
import GcSettingsEngine from '@/components/organisms/GcSettingsEngine.vue'
import GcSettingsWorktrees from '@/components/organisms/GcSettingsWorktrees.vue'
import GcSettingsSigning from '@/components/organisms/GcSettingsSigning.vue'
import GcSettingsModelProviders from '@/components/organisms/GcSettingsModelProviders.vue'
import GcKeyCap from '@/components/atoms/GcKeyCap.vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import GcSettingsToggle from '@/components/atoms/GcSettingsToggle.vue'
import GcDependencySettings from '@/components/molecules/GcDependencySettings.vue'
import { DEPENDENCY_SETTINGS_SECTION } from '@/constants/dependencyInsights'
import { reservesMacOsChromeInset } from '@/composables/usePlatform'
import { KEYBOARD_SHORTCUTS, keyboardShortcutChord } from '@/constants/keyboardShortcuts'
import { ACCENT_OPTIONS, CONTENT_WIDTH_OPTIONS, DEFAULT_UI_FONT_SIZE_PX, DENSITY_OPTIONS, MAX_UI_FONT_SIZE_PX, MIN_UI_FONT_SIZE_PX, SETTINGS_COPY, SETTINGS_DETAIL_COPY, SETTINGS_STORE_FIELDS, THEME_OPTIONS, UI_FONT_OFFSET_TOKEN, UI_FONT_SIZE_TOKEN } from '@/constants/settings'
import type { SettingsSection } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'

defineProps<{ section: SettingsSection }>()
const settings = useSettingsStore()
const pullRequests = usePullRequestDashboardStore()
const { store, application, busy, loaded, density, theme, accent, fontSizePx, contentWidth, restoreSessionOnLaunch } = storeToRefs(settings)
const isMac = reservesMacOsChromeInset()
const previewFontSizePx = ref(fontSizePx.value)

watch(fontSizePx, value => { previewFontSizePx.value = value })

onBeforeUnmount(() => {
  if (typeof document === 'undefined') return
  document.documentElement.style.setProperty(UI_FONT_SIZE_TOKEN, `${fontSizePx.value}px`)
  document.documentElement.style.setProperty(UI_FONT_OFFSET_TOKEN, `${fontSizePx.value - DEFAULT_UI_FONT_SIZE_PX}px`)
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
</script>

<template>
  <GcSettingsGroup v-if="section.comingSoon" :title="SETTINGS_DETAIL_COPY.unavailableGroup">
    <p class="gc-settings-row gc-settings-description" role="status">{{ SETTINGS_DETAIL_COPY.plannedReason }}</p>
  </GcSettingsGroup>
  <GcSettingsGroup v-else-if="section.id === 'general'" :title="SETTINGS_DETAIL_COPY.preferences">
    <GcSettingsRow :label="SETTINGS_COPY.restoreSessionLabel" :description="SETTINGS_COPY.restoreSessionHint" control-id="restore-session">
      <GcSettingsToggle id="restore-session" :checked="restoreSessionOnLaunch" :disabled="busy || !loaded" @change="settings.setRestoreSessionOnLaunch($event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.prAutoSyncLabel" :description="SETTINGS_COPY.prAutoSyncHint" control-id="pr-auto-sync">
      <GcSettingsToggle id="pr-auto-sync" :checked="pullRequests.automaticSyncEnabled" @change="pullRequests.setAutomaticSyncEnabled($event)" />
    </GcSettingsRow>
  </GcSettingsGroup>
  <GcSettingsGroup v-else-if="section.id === 'appearance'" :title="SETTINGS_DETAIL_COPY.preferences">
    <GcSettingsRow :label="SETTINGS_COPY.densityLabel" :description="SETTINGS_COPY.densityHint">
      <GcSettingsSegmented :model-value="density" :label="SETTINGS_COPY.densityLabel" :options="DENSITY_OPTIONS" :disabled="busy || !loaded" @update:model-value="settings.setDensity($event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.themeLabel" :description="SETTINGS_COPY.themeHint">
      <GcSettingsSegmented :model-value="theme" :label="SETTINGS_COPY.themeLabel" :options="THEME_OPTIONS" :disabled="busy || !loaded" @update:model-value="settings.setTheme($event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.accentLabel" :description="SETTINGS_COPY.accentHint">
      <div class="gc-settings-accent-options" role="group" :aria-label="SETTINGS_COPY.accentLabel">
        <button v-for="option in ACCENT_OPTIONS" :key="option.value" type="button" :aria-pressed="accent === option.value" :disabled="busy || !loaded" @click="settings.setAccent(option.value)"><span class="gc-settings-accent-swatch" :data-accent="option.value" aria-hidden="true" />{{ option.label }}</button>
      </div>
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.fontSizeLabel" :description="SETTINGS_COPY.fontSizeHint" control-id="gc-ui-font-size">
      <input id="gc-ui-font-size" class="gc-settings-font-size" type="range" :min="MIN_UI_FONT_SIZE_PX" :max="MAX_UI_FONT_SIZE_PX" :value="previewFontSizePx" :disabled="busy || !loaded" :aria-valuetext="`${previewFontSizePx} px`" @input="updateFontSize" @change="saveFontSize">
      <span class="gc-settings-value">{{ previewFontSizePx }} px</span>
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.contentWidthLabel" :description="SETTINGS_COPY.contentWidthHint">
      <GcSettingsSegmented :model-value="contentWidth" :label="SETTINGS_COPY.contentWidthLabel" :options="CONTENT_WIDTH_OPTIONS" :disabled="busy || !loaded" @update:model-value="settings.setContentWidth($event)" />
    </GcSettingsRow>
    <div class="gc-settings-row">
      <div class="gc-settings-preview" data-settings-appearance-preview>
        <strong>{{ SETTINGS_COPY.previewTitle }}</strong>
        <p>{{ SETTINGS_COPY.previewText }}</p>
        <span class="gc-settings-preview-action">{{ SETTINGS_COPY.previewAction }}</span>
      </div>
    </div>
  </GcSettingsGroup>
  <template v-else-if="section.id === 'keyboard'">
    <GcSettingsGroup :title="SETTINGS_DETAIL_COPY.shortcutsGroup">
      <div v-for="shortcut in KEYBOARD_SHORTCUTS" :key="shortcut.id" class="gc-settings-row">
        <span class="gc-settings-label">{{ shortcut.label }}</span>
        <span class="flex items-center gap-gc-4">
          <GcKeyCap v-for="(token, index) in keyboardShortcutChord(shortcut, isMac)" :key="index" :token="token" />
        </span>
      </div>
    </GcSettingsGroup>
    <p class="gc-settings-description">{{ SETTINGS_COPY.keyboardHint }}</p>
  </template>
  <GcSettingsEngine v-else-if="section.id === 'engine'" />
  <GcSettingsSigning v-else-if="section.id === 'signing'" />
  <GcSettingsWorktrees v-else-if="section.id === 'worktrees'" />
  <GcSettingsAccounts v-else-if="section.id === 'accounts'" />
  <GcSettingsModelProviders v-else-if="section.id === 'providers'" />
  <GcSettingsGroup v-else-if="section.id === 'storage'" :title="SETTINGS_DETAIL_COPY.storeGroup">
    <template v-if="store">
      <div v-for="field in SETTINGS_STORE_FIELDS" :key="field.key" class="gc-settings-row">
        <span class="gc-settings-label">{{ field.label }}</span>
        <span class="gc-settings-value">{{ store[field.key] }}</span>
      </div>
    </template>
    <div class="gc-settings-row">
      <button type="button" class="gc-settings-button" @click="settings.loadIdentities()">{{ SETTINGS_DETAIL_COPY.refresh }}</button>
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
