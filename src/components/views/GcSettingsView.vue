<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed, onMounted, ref, watch } from 'vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcPageTemplate from '@/components/templates/GcPageTemplate.vue'
import GcSettingsNavigation from '@/components/organisms/GcSettingsNavigation.vue'
import GcSettingsSectionContent from '@/components/organisms/GcSettingsSectionContent.vue'
import GcSettingsLiveEffect from '@/components/organisms/GcSettingsLiveEffect.vue'
import { SETTINGS_COPY, SETTINGS_DESCRIPTIONS, SETTINGS_ENGINE_COPY, SETTINGS_SECTIONS } from '@/constants/settings'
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
  <GcPageTemplate
    root-tag="section"
    class="gc-settings"
    :aria-label="SETTINGS_COPY.title"
  >
    <template #header><header class="gc-settings-toolbar">
      <h1>{{ SETTINGS_COPY.title }}</h1>
      <span v-if="section === 'engine' && !settings.loading && !settings.saving" class="gc-settings-description">{{ SETTINGS_ENGINE_COPY.optionsNote }}</span>
      <GcButton
        unstyled
        :aria-label="SETTINGS_COPY.back"
        class="gc-settings-button"
        @click="shell.closeSettings()"
      >
        {{ SETTINGS_COPY.back }}
        <GcIcon
          name="close"
          size="tiny"
        />
      </GcButton>
    </header></template>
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
      </div>
      <GcSettingsLiveEffect v-if="current" :section="current" />
    </div>
  </GcPageTemplate>
</template>
