<script setup lang="ts">
import { storeToRefs } from 'pinia'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsToggle from '@/components/atoms/GcSettingsToggle.vue'
import { DENSITY_OPTIONS, SETTINGS_COPY, SETTINGS_DETAIL_COPY, SETTINGS_SHORTCUTS, SETTINGS_STORE_FIELDS } from '@/constants/settings'
import type { SettingsSection } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'

defineProps<{ section: SettingsSection }>()
const settings = useSettingsStore()
const { store, application, busy, loaded, density, restoreSessionOnLaunch } = storeToRefs(settings)
</script>

<template>
  <GcSettingsGroup v-if="section.blockedBy !== null" :title="SETTINGS_DETAIL_COPY.unavailableGroup">
    <div class="gc-settings-row" aria-disabled="true">
      <div>
        <h4 class="gc-settings-label">{{ SETTINGS_COPY.unavailableTitle }}</h4>
        <p class="gc-settings-description">{{ SETTINGS_COPY.unavailableReason }} {{ section.blockedBy }}.</p>
      </div>
    </div>
  </GcSettingsGroup>
  <GcSettingsGroup v-else-if="section.id === 'general'" :title="SETTINGS_DETAIL_COPY.preferences">
    <div class="gc-settings-row">
      <div>
        <label class="gc-settings-label" for="restore-session">{{ SETTINGS_COPY.restoreSessionLabel }}</label>
        <p class="gc-settings-description">{{ SETTINGS_COPY.restoreSessionHint }}</p>
      </div>
      <GcSettingsToggle id="restore-session" :checked="restoreSessionOnLaunch" :disabled="busy || !loaded" @change="settings.setRestoreSessionOnLaunch($event)" />
    </div>
  </GcSettingsGroup>
  <GcSettingsGroup v-else-if="section.id === 'appearance'" :title="SETTINGS_DETAIL_COPY.preferences">
    <div class="gc-settings-row">
      <div>
        <h4 id="settings-density-label" class="gc-settings-label">{{ SETTINGS_COPY.densityLabel }}</h4>
        <p class="gc-settings-description">{{ SETTINGS_COPY.densityHint }}</p>
      </div>
      <div class="gc-settings-segmented" role="group" aria-labelledby="settings-density-label">
        <button v-for="option in DENSITY_OPTIONS" :key="option.value" type="button" :aria-pressed="density === option.value" :disabled="busy || !loaded" @click="settings.setDensity(option.value)">{{ option.label }}</button>
      </div>
    </div>
  </GcSettingsGroup>
  <template v-else-if="section.id === 'keyboard'">
    <GcSettingsGroup :title="SETTINGS_DETAIL_COPY.shortcutsGroup">
      <div v-for="shortcut in SETTINGS_SHORTCUTS" :key="shortcut.id" class="gc-settings-row">
        <span class="gc-settings-label">{{ shortcut.label }}</span>
        <kbd class="gc-settings-key">{{ shortcut.keys }}</kbd>
      </div>
    </GcSettingsGroup>
    <p class="gc-settings-description">{{ SETTINGS_COPY.keyboardHint }}</p>
  </template>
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
