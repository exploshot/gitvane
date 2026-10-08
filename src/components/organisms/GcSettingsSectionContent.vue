<script setup lang="ts">
import { storeToRefs } from 'pinia'
import GcSettingsAccounts from '@/components/organisms/GcSettingsAccounts.vue'
import GcSettingsEngine from '@/components/organisms/GcSettingsEngine.vue'
import GcSettingsModelProviders from '@/components/organisms/GcSettingsModelProviders.vue'
import GcKeyCap from '@/components/atoms/GcKeyCap.vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import GcSettingsToggle from '@/components/atoms/GcSettingsToggle.vue'
import { reservesMacOsChromeInset } from '@/composables/usePlatform'
import { KEYBOARD_SHORTCUTS, keyboardShortcutChord } from '@/constants/keyboardShortcuts'
import { DENSITY_OPTIONS, SETTINGS_COPY, SETTINGS_DETAIL_COPY, SETTINGS_STORE_FIELDS, THEME_OPTIONS } from '@/constants/settings'
import type { SettingsSection } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'

defineProps<{ section: SettingsSection }>()
const settings = useSettingsStore()
const { store, application, busy, loaded, density, theme, restoreSessionOnLaunch } = storeToRefs(settings)
const isMac = reservesMacOsChromeInset()
</script>

<template>
  <GcSettingsGroup v-if="section.comingSoon" :title="SETTINGS_DETAIL_COPY.unavailableGroup">
    <div class="gc-settings-row" aria-disabled="true">
      <div>
        <h4 class="gc-settings-label">{{ SETTINGS_COPY.comingSoonTitle }}</h4>
        <p class="gc-settings-description">{{ SETTINGS_COPY.unavailableReason }}</p>
      </div>
    </div>
  </GcSettingsGroup>
  <GcSettingsGroup v-else-if="section.id === 'general'" :title="SETTINGS_DETAIL_COPY.preferences">
    <GcSettingsRow :label="SETTINGS_COPY.restoreSessionLabel" :description="SETTINGS_COPY.restoreSessionHint" control-id="restore-session">
      <GcSettingsToggle id="restore-session" :checked="restoreSessionOnLaunch" :disabled="busy || !loaded" @change="settings.setRestoreSessionOnLaunch($event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.prAutoSyncLabel" :description="SETTINGS_COPY.prAutoSyncHint" />
  </GcSettingsGroup>
  <GcSettingsGroup v-else-if="section.id === 'appearance'" :title="SETTINGS_DETAIL_COPY.preferences">
    <GcSettingsRow :label="SETTINGS_COPY.densityLabel" :description="SETTINGS_COPY.densityHint">
      <GcSettingsSegmented :model-value="density" :label="SETTINGS_COPY.densityLabel" :options="DENSITY_OPTIONS" :disabled="busy || !loaded" @update:model-value="settings.setDensity($event)" />
    </GcSettingsRow>
    <GcSettingsRow :label="SETTINGS_COPY.themeLabel" :description="SETTINGS_COPY.themeHint">
      <GcSettingsSegmented :model-value="theme" :label="SETTINGS_COPY.themeLabel" :options="THEME_OPTIONS" :disabled="busy || !loaded" @update:model-value="settings.setTheme($event)" />
    </GcSettingsRow>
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
  <GcSettingsAccounts v-else-if="section.id === 'accounts'" />
  <GcSettingsModelProviders v-else-if="section.id === 'providers'" />
  <GcSettingsGroup v-else-if="section.id === 'storage'" :title="SETTINGS_DETAIL_COPY.storeGroup">
    <template v-if="store">
      <div v-for="field in SETTINGS_STORE_FIELDS" :key="field.key" class="gc-settings-row">
        <span class="gc-settings-label">{{ field.label }}</span>
        <span class="gc-settings-value">{{ store[field.key] }}</span>
      </div>
    </template>
    <p v-else class="gc-settings-row gc-settings-description">{{ SETTINGS_DETAIL_COPY.identityUnavailable }} {{ SETTINGS_DETAIL_COPY.identityReason }}</p>
    <div class="gc-settings-row">
      <button type="button" class="gc-settings-button" @click="settings.loadIdentities()">{{ SETTINGS_DETAIL_COPY.refresh }}</button>
    </div>
  </GcSettingsGroup>
  <GcSettingsGroup v-else :title="SETTINGS_DETAIL_COPY.application">
    <template v-if="application">
      <div class="gc-settings-row"><span class="gc-settings-label">{{ SETTINGS_COPY.aboutName }}</span><span class="gc-settings-value">{{ application.name }}</span></div>
      <div class="gc-settings-row"><span class="gc-settings-label">{{ SETTINGS_COPY.aboutVersion }}</span><span class="gc-settings-value">{{ application.version }}</span></div>
    </template>
    <p v-else class="gc-settings-row gc-settings-description">{{ SETTINGS_DETAIL_COPY.applicationUnavailable }}</p>
  </GcSettingsGroup>
</template>
