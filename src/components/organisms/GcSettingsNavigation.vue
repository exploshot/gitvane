<script setup lang="ts">
import { computed, ref } from 'vue'
import GcSettingsTextInput from '@/components/atoms/GcSettingsTextInput.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { SETTINGS_COPY, SETTINGS_DETAIL_COPY, SETTINGS_GROUPS, SETTINGS_SECTIONS, SETTINGS_SECTION_ICONS } from '@/constants/settings'
import type { SettingsSectionId } from '@/constants/settings'
import type { StoreIdentity } from '@/types/generated/bindings'

defineProps<{ selected: SettingsSectionId; store: StoreIdentity | null }>()
const emit = defineEmits<{ select: [section: SettingsSectionId] }>()
const search = ref('')
const groups = computed(() => SETTINGS_GROUPS.map(group => ({
  ...group,
  sections: SETTINGS_SECTIONS.filter(section => section.group === group.id && section.label.toLowerCase().includes(search.value.trim().toLowerCase())),
})).filter(group => group.sections.length > 0))
</script>

<template>
  <nav class="gc-settings-nav" :aria-label="SETTINGS_COPY.title">
    <div class="gc-settings-nav-heading">
      <h1>{{ SETTINGS_COPY.title }}</h1>
      <label class="gc-settings-search">
        <GcIcon name="search" size="tiny" />
        <GcSettingsTextInput v-model="search" type="search" :label="SETTINGS_DETAIL_COPY.search" :placeholder="SETTINGS_DETAIL_COPY.search" />
      </label>
    </div>
    <div class="gc-settings-nav-sections">
      <div v-for="group in groups" :key="group.id" class="gc-settings-nav-group">
        <h2>{{ group.label }}</h2>
        <button v-for="section in group.sections" :key="section.id" type="button" :data-settings-section="section.id" :aria-current="selected === section.id ? 'page' : undefined" @click="emit('select', section.id)">
          <GcIcon :name="SETTINGS_SECTION_ICONS[section.id]" size="control" />
          {{ section.label }}
        </button>
      </div>
      <p v-if="groups.length === 0" class="gc-settings-description">{{ SETTINGS_DETAIL_COPY.noResults }}</p>
    </div>
    <footer class="gc-settings-nav-footer" data-settings-store-identity>
      <template v-if="store">
        <p>{{ SETTINGS_DETAIL_COPY.storedIn }} <span class="font-mono text-tx2">{{ store.fileName }}</span></p>
        <p>{{ SETTINGS_DETAIL_COPY.schema }} <span class="font-mono text-tx2">{{ store.schemaVersion }}</span></p>
        <p>{{ SETTINGS_DETAIL_COPY.migrationUnavailable }}</p>
      </template>
      <template v-else>
        <p>{{ SETTINGS_DETAIL_COPY.identityUnavailable }}</p>
        <p>{{ SETTINGS_DETAIL_COPY.identityReason }}</p>
      </template>
    </footer>
  </nav>
</template>
