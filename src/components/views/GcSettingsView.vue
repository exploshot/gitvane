<script setup lang="ts">
import { DEPENDENCY_SETTINGS_SECTION } from '@/constants/dependencyInsights'
import { computed, onMounted, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'
import GcDependencySettings from '@/components/molecules/GcDependencySettings.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcSettingsNavigation from '@/components/organisms/GcSettingsNavigation.vue'
import GcSettingsSectionContent from '@/components/organisms/GcSettingsSectionContent.vue'
import GcSettingsLiveEffect from '@/components/organisms/GcSettingsLiveEffect.vue'
import { retrySessionPersistence } from '@/composables/useSessionPersistence'
import { DEFAULT_SETTINGS_SECTION, SETTINGS_COPY, SETTINGS_DESCRIPTIONS, SETTINGS_ENGINE_COPY, SETTINGS_SECTIONS, SETTINGS_TOAST_KEYS } from '@/constants/settings'
import type { SettingsSection, SettingsSectionId } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import '@/styles/settings.css'

const settings = useSettingsStore()
const shell = useShellStore()
const toasts = useToastStore()
const { error, identityError, sessionReadError, sessionError, busy, loading } = storeToRefs(settings)
const section = ref<SettingsSectionId>(DEFAULT_SETTINGS_SECTION)
const current = computed<SettingsSection>(() => SETTINGS_SECTIONS.find(entry => entry.id === section.value) ?? SETTINGS_SECTIONS[0])

watch(error, value => {
  if (value !== null) toasts.show({ key: SETTINGS_TOAST_KEYS.operation, kind: 'error', message: value })
  else toasts.remove(SETTINGS_TOAST_KEYS.operation)
}, { immediate: true })

watch(sessionError, value => {
  if (value !== null) toasts.show({
    key: SETTINGS_TOAST_KEYS.session,
    kind: 'error',
    message: value,
    action: { label: SETTINGS_COPY.retrySession, run: retrySession },
  })
  else toasts.remove(SETTINGS_TOAST_KEYS.session)
}, { immediate: true })

watch(identityError, value => {
  if (value !== null) toasts.show({ key: SETTINGS_TOAST_KEYS.identityRead, kind: 'error', message: value })
})

watch(sessionReadError, value => {
  if (value !== null) toasts.show({ key: SETTINGS_TOAST_KEYS.sessionRead, kind: 'error', message: value })
})

async function retrySession(): Promise<void> {
  await retrySessionPersistence()
}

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
        role="status"
      >
        {{ loading ? SETTINGS_COPY.loading : busy ? SETTINGS_COPY.saving : section === 'engine' ? SETTINGS_ENGINE_COPY.optionsNote : SETTINGS_COPY.persistedNote }}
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
          <h2>
            {{ current.label }}
          </h2>
          <p class="gc-settings-description">
            {{ SETTINGS_DESCRIPTIONS[section] }}
          </p>
        </header>
        <GcSettingsSectionContent :section="current" />
        <GcDependencySettings v-if="section === DEPENDENCY_SETTINGS_SECTION" />
      </div>
      <GcSettingsLiveEffect :section="current" />
    </div>
  </section>
</template>
