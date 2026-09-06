<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { storeToRefs } from 'pinia'

import GcIcon from '@/components/atoms/GcIcon.vue'
import { retrySessionPersistence } from '@/composables/useSessionPersistence'
import {
  DEFAULT_SETTINGS_SECTION,
  DENSITY_OPTIONS,
  DENSITY_SPACING_CLASSES,
  SETTINGS_ALERTS_CLASSES,
  SETTINGS_BODY_CLASSES,
  SETTINGS_CONTENT_CLASSES,
  SETTINGS_COPY,
  SETTINGS_ERROR_CLASSES,
  SETTINGS_GROUPS,
  SETTINGS_HEADER_CLASSES,
  SETTINGS_HINT_CLASSES,
  SETTINGS_KEYS_CLASSES,
  SETTINGS_LABEL_CLASSES,
  SETTINGS_NAV_CLASSES,
  SETTINGS_NAV_GROUP_CLASSES,
  SETTINGS_NAV_GROUP_LABEL_CLASSES,
  SETTINGS_NAV_ITEM_ACTIVE_CLASSES,
  SETTINGS_NAV_ITEM_BLOCKED_CLASSES,
  SETTINGS_NAV_ITEM_CLASSES,
  SETTINGS_PANEL_CLASSES,
  SETTINGS_ROW_CLASSES,
  SETTINGS_SECTIONS,
  SETTINGS_SHORTCUTS,
  SETTINGS_UNAVAILABLE_CLASSES,
  SETTINGS_UNAVAILABLE_TITLE_CLASSES,
  SETTINGS_VALUE_CLASSES,
} from '@/constants/settings'
import type { SettingsGroupId, SettingsSection, SettingsSectionId } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'
import type { SurfaceDensity } from '@/types/generated/bindings'

const settings = useSettingsStore()
const shell = useShellStore()
const { settings: values, store, application, error, sessionError, density, busy } = storeToRefs(settings)
const retryingSession = ref(false)
async function retrySession(): Promise<void> {
  retryingSession.value = true
  try { await retrySessionPersistence() } finally { retryingSession.value = false }
}
const section = ref<SettingsSectionId>(DEFAULT_SETTINGS_SECTION)

const current = computed<SettingsSection>(
  () => SETTINGS_SECTIONS.find((entry) => entry.id === section.value) ?? SETTINGS_SECTIONS[0],
)

onMounted(() => {
  void settings.load()
  void settings.loadIdentities()
})

function sectionsOf(group: SettingsGroupId): readonly SettingsSection[] {
  return SETTINGS_SECTIONS.filter((entry) => entry.group === group)
}

function rowClasses(): string {
  return `${SETTINGS_ROW_CLASSES} ${DENSITY_SPACING_CLASSES[density.value]}`
}

function chooseDensity(next: SurfaceDensity): void {
  void settings.setDensity(next)
}

function toggleRestore(event: Event): void {
  const target = event.target
  if (!(target instanceof HTMLInputElement)) return
  void settings.setRestoreSessionOnLaunch(target.checked)
}
</script>

<template>
  <section :class="SETTINGS_PANEL_CLASSES" :aria-label="SETTINGS_COPY.title">
    <header :class="SETTINGS_HEADER_CLASSES">
      <h1 class="text-gc-15 font-semibold">{{ SETTINGS_COPY.title }}</h1>
      <span :class="SETTINGS_HINT_CLASSES">{{ busy ? SETTINGS_COPY.saving : SETTINGS_COPY.persistedNote }}</span>
      <button type="button" :aria-label="SETTINGS_COPY.back" :title="SETTINGS_COPY.back" class="ml-auto flex items-center gap-gc-8 rounded-gc-6 border border-bd px-gc-12 py-gc-6 text-gc-12 text-tx2 hover:bg-elev" @click="shell.closeSettings()">
        {{ SETTINGS_COPY.back }}
        <GcIcon name="close" size="tiny" />
      </button>
    </header>
    <div v-if="error !== null || sessionError !== null" :class="SETTINGS_ALERTS_CLASSES">
      <p v-if="error !== null" role="alert" :class="SETTINGS_ERROR_CLASSES">{{ error }}</p>
      <div v-if="sessionError !== null" class="flex items-center gap-gc-12">
        <p role="alert" :class="SETTINGS_ERROR_CLASSES">{{ sessionError }}</p>
        <button type="button" :disabled="retryingSession" class="shrink-0 rounded-gc-4 border border-bd px-gc-8 py-gc-4 text-gc-12" @click="retrySession">{{ SETTINGS_COPY.retrySession }}</button>
      </div>
    </div>
    <div :class="SETTINGS_BODY_CLASSES">
      <nav :class="SETTINGS_NAV_CLASSES" :aria-label="SETTINGS_COPY.title">
        <div v-for="group in SETTINGS_GROUPS" :key="group.id" :class="SETTINGS_NAV_GROUP_CLASSES">
          <span :class="SETTINGS_NAV_GROUP_LABEL_CLASSES">{{ group.label }}</span>
          <button
            v-for="entry in sectionsOf(group.id)"
            :key="entry.id"
            type="button"
            :aria-current="section === entry.id"
            :class="[
              SETTINGS_NAV_ITEM_CLASSES,
              section === entry.id ? SETTINGS_NAV_ITEM_ACTIVE_CLASSES : '',
              entry.blockedBy === null ? '' : SETTINGS_NAV_ITEM_BLOCKED_CLASSES,
            ]"
            @click="section = entry.id"
          >
            {{ entry.label }}
          </button>
        </div>
      </nav>
      <div :class="SETTINGS_CONTENT_CLASSES">
        <h2 class="mb-gc-20 text-gc-15 font-semibold">{{ current.label }}</h2>
        <div v-if="current.blockedBy !== null" :class="SETTINGS_UNAVAILABLE_CLASSES">
          <span :class="SETTINGS_UNAVAILABLE_TITLE_CLASSES">{{ SETTINGS_COPY.unavailableTitle }}</span>
          <p :class="SETTINGS_HINT_CLASSES">{{ SETTINGS_COPY.unavailableReason }} {{ current.blockedBy }}.</p>
        </div>
        <div v-else-if="section === 'general'" :class="rowClasses()">
          <span>
            <label :class="SETTINGS_LABEL_CLASSES" for="restore-session">{{ SETTINGS_COPY.restoreSessionLabel }}</label>
            <p :class="SETTINGS_HINT_CLASSES">{{ SETTINGS_COPY.restoreSessionHint }}</p>
          </span>
          <input
            id="restore-session"
            type="checkbox"
            :checked="values.general.restoreSessionOnLaunch"
            :disabled="busy"
            @change="toggleRestore"
          >
        </div>
        <div v-else-if="section === 'appearance'" :class="rowClasses()">
          <span>
            <span :class="SETTINGS_LABEL_CLASSES">{{ SETTINGS_COPY.densityLabel }}</span>
            <p :class="SETTINGS_HINT_CLASSES">{{ SETTINGS_COPY.densityHint }}</p>
          </span>
          <span class="flex gap-gc-7">
            <button
              v-for="option in DENSITY_OPTIONS"
              :key="option.value"
              type="button"
              :aria-pressed="density === option.value"
              :disabled="busy"
              :class="[SETTINGS_NAV_ITEM_CLASSES, density === option.value ? SETTINGS_NAV_ITEM_ACTIVE_CLASSES : '']"
              @click="chooseDensity(option.value)"
            >
              {{ option.label }}
            </button>
          </span>
        </div>
        <template v-else-if="section === 'keyboard'">
          <p :class="SETTINGS_HINT_CLASSES">{{ SETTINGS_COPY.keyboardHint }}</p>
          <div v-for="shortcut in SETTINGS_SHORTCUTS" :key="shortcut.id" :class="rowClasses()">
            <span :class="SETTINGS_LABEL_CLASSES">{{ shortcut.label }}</span>
            <span :class="SETTINGS_KEYS_CLASSES">{{ shortcut.keys }}</span>
          </div>
        </template>
        <template v-else-if="section === 'storage'">
          <p v-if="store === null" :class="SETTINGS_HINT_CLASSES">{{ SETTINGS_COPY.loading }}</p>
          <template v-else>
            <div :class="rowClasses()">
              <span :class="SETTINGS_LABEL_CLASSES">{{ SETTINGS_COPY.storeFile }}</span>
              <span :class="SETTINGS_VALUE_CLASSES">{{ store.fileName }}</span>
            </div>
            <div :class="rowClasses()">
              <span :class="SETTINGS_LABEL_CLASSES">{{ SETTINGS_COPY.storeSchema }}</span>
              <span :class="SETTINGS_VALUE_CLASSES">{{ store.schemaVersion }}</span>
            </div>
            <div :class="rowClasses()">
              <span :class="SETTINGS_LABEL_CLASSES">{{ SETTINGS_COPY.storeGraphRows }}</span>
              <span :class="SETTINGS_VALUE_CLASSES">{{ store.commitGraphCacheRows }}</span>
            </div>
            <div :class="rowClasses()">
              <span :class="SETTINGS_LABEL_CLASSES">{{ SETTINGS_COPY.storeViewRows }}</span>
              <span :class="SETTINGS_VALUE_CLASSES">{{ store.worktreeViewStateRows }}</span>
            </div>
            <div :class="rowClasses()">
              <span :class="SETTINGS_LABEL_CLASSES">{{ SETTINGS_COPY.storeSettingsRows }}</span>
              <span :class="SETTINGS_VALUE_CLASSES">{{ store.appSettingsRows }}</span>
            </div>
            <div :class="rowClasses()">
              <span :class="SETTINGS_LABEL_CLASSES">{{ SETTINGS_COPY.storeSessionRows }}</span>
              <span :class="SETTINGS_VALUE_CLASSES">{{ store.workspaceSessionRows }}</span>
            </div>
          </template>
        </template>
        <template v-else>
          <p v-if="application === null" :class="SETTINGS_HINT_CLASSES">{{ SETTINGS_COPY.loading }}</p>
          <template v-else>
            <div :class="rowClasses()">
              <span :class="SETTINGS_LABEL_CLASSES">{{ SETTINGS_COPY.aboutName }}</span>
              <span :class="SETTINGS_VALUE_CLASSES">{{ application.name }}</span>
            </div>
            <div :class="rowClasses()">
              <span :class="SETTINGS_LABEL_CLASSES">{{ SETTINGS_COPY.aboutVersion }}</span>
              <span :class="SETTINGS_VALUE_CLASSES">{{ application.version }}</span>
            </div>
          </template>
        </template>
      </div>
    </div>
  </section>
</template>
