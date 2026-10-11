<script setup lang="ts">
import { DEPENDENCY_SETTINGS_SECTION } from '@/constants/dependencyInsights'
import { computed, onMounted, ref, watch } from 'vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import GcDependencySettings from '@/components/molecules/GcDependencySettings.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcSettingsNavigation from '@/components/organisms/GcSettingsNavigation.vue'
import GcSettingsSectionContent from '@/components/organisms/GcSettingsSectionContent.vue'
import GcSettingsLiveEffect from '@/components/organisms/GcSettingsLiveEffect.vue'
import { MODEL_PROVIDER_COPY, SETTINGS_COPY, SETTINGS_DESCRIPTIONS, SETTINGS_ENGINE_COPY, SETTINGS_SECTIONS } from '@/constants/settings'
import type { SettingsSectionId } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'
import '@/styles/settings.css'

const settings = useSettingsStore()
const shell = useShellStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => settings.loading,
  subject: () => SETTINGS_COPY.loading, failure: () => settings.error })
useBackgroundStatusTask({ kind: 'component-progress', active: () => settings.saving,
  subject: () => SETTINGS_COPY.saving, failure: () => settings.error })
const section = ref<SettingsSectionId>(shell.settingsSection)
const current = computed(() => SETTINGS_SECTIONS.find(entry => entry.id === section.value))
watch(section, value => { shell.settingsSection = value })
watch(() => shell.settingsSection, value => { section.value = value })

onMounted(() => {
  void settings.load()
  void settings.loadIdentities()
})
</script>

<template>
  <section
    class="gc-settings"
    :aria-label="SETTINGS_COPY.title"
  >
    <header class="gc-settings-toolbar">
      <span
        class="gc-settings-description"
      >
        {{ settings.loading || settings.saving ? '' : section === 'engine' ? SETTINGS_ENGINE_COPY.optionsNote : section === 'providers' ? MODEL_PROVIDER_COPY.statusNote : SETTINGS_COPY.persistedNote }}
      </span>
      <button
        type="button"
        :aria-label="SETTINGS_COPY.back"
        class="gc-settings-button"
        @click="shell.closeSettings()"
      >
        {{ SETTINGS_COPY.back }}
        <GcIcon
          name="close"
          size="tiny"
        />
      </button>
    </header>
    <div class="gc-settings-body">
      <GcSettingsNavigation
        :selected="section"
        @select="section = $event"
      />
      <div class="gc-settings-detail">
        <header class="gc-settings-section-heading">
          <h2>{{ current?.label ?? SETTINGS_COPY.unknownSection }}</h2>
          <p v-if="current" class="gc-settings-description">{{ SETTINGS_DESCRIPTIONS[current.id] }}</p>
          <p v-else class="gc-settings-description" role="status">{{ SETTINGS_COPY.unknownSectionReason }}</p>
        </header>
        <GcSettingsSectionContent v-if="current" :section="current" />
        <GcDependencySettings v-if="current?.id === DEPENDENCY_SETTINGS_SECTION" />
      </div>
      <GcSettingsLiveEffect v-if="current" :section="current" />
    </div>
  </section>
</template>
