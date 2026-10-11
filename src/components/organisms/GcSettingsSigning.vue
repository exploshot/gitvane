<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import GcSettingsToggle from '@/components/atoms/GcSettingsToggle.vue'
import GcSettingsTextInput from '@/components/atoms/GcSettingsTextInput.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { SIGNING_COPY as copy, SIGNING_EFFECTIVE_FIELDS, SIGNING_FORMAT_OPTIONS, SIGNING_KEYS } from '@/constants/settings'
import { useRepositoryStore } from '@/stores/repository'
import { useSigningStore } from '@/stores/signing'

const signing = useSigningStore()
const repository = useRepositoryStore()
const key = ref('')
const gpgProgram = ref('')
const sshProgram = ref('')
watch(() => signing.value?.global, value => {
  key.value = value?.key ?? ''
  gpgProgram.value = value?.gpgProgram ?? ''
  sshProgram.value = value?.sshProgram ?? ''
}, { immediate: true })
watch(() => repository.repoPath, path => { void signing.load(path) }, { immediate: true })
useBackgroundStatusTask({ kind: 'component-progress', active: () => signing.loading,
  subject: () => copy.group })
const effectiveRows = computed(() => SIGNING_EFFECTIVE_FIELDS.map(field => ({
  label: field.label, value: signing.value?.effective?.[field.key] ?? null,
})))
function save(field: string, value: string): void { void signing.set(field, value, repository.repoPath) }
function show(value: { value: string | null; level: string | null }): string {
  return copy.source(value.value ?? copy.unset, value.level)
}
</script>

<template>
  <GcSettingsGroup :title="copy.group">
    <template v-if="signing.value">
      <GcSettingsRow :label="copy.format">
        <GcSettingsSegmented :model-value="signing.value.global.format" :label="copy.format" :options="SIGNING_FORMAT_OPTIONS"
          :disabled="signing.saving" @update:model-value="save(SIGNING_KEYS.format, $event)" />
      </GcSettingsRow>
      <GcSettingsRow :label="copy.key" :description="copy.keyHint">
        <GcSettingsTextInput v-model="key" :label="copy.key" :placeholder="copy.keyPlaceholder" mono :disabled="signing.saving" @blur="save(SIGNING_KEYS.key, key)" />
      </GcSettingsRow>
      <GcSettingsRow :label="copy.commits" control-id="sign-commits">
        <GcSettingsToggle id="sign-commits" :checked="signing.value.global.commitSign" :disabled="signing.saving"
          @change="save(SIGNING_KEYS.commits, String($event))" />
      </GcSettingsRow>
      <GcSettingsRow :label="copy.tags" control-id="sign-tags">
        <GcSettingsToggle id="sign-tags" :checked="signing.value.global.tagSign" :disabled="signing.saving"
          @change="save(SIGNING_KEYS.tags, String($event))" />
      </GcSettingsRow>
      <GcSettingsRow :label="copy.gpgProgram">
        <GcSettingsTextInput v-model="gpgProgram" :label="copy.gpgProgram" :placeholder="copy.gpgProgramPlaceholder" mono :disabled="signing.saving" @blur="save(SIGNING_KEYS.gpgProgram, gpgProgram)" />
      </GcSettingsRow>
      <GcSettingsRow :label="copy.sshProgram">
        <GcSettingsTextInput v-model="sshProgram" :label="copy.sshProgram" :placeholder="copy.sshProgramPlaceholder" mono :disabled="signing.saving" @blur="save(SIGNING_KEYS.sshProgram, sshProgram)" />
      </GcSettingsRow>
    </template>
  </GcSettingsGroup>
  <GcSettingsGroup :title="copy.effectiveGroup">
    <p v-if="repository.repoPath === null" class="gc-settings-row gc-settings-description">{{ copy.noRepository }}</p>
    <template v-else-if="signing.value?.effective">
      <div v-for="field in effectiveRows" :key="field.label" class="gc-settings-row">
        <span class="gc-settings-label">{{ field.label }}</span>
        <span v-if="field.value" class="gc-settings-value">{{ show(field.value) }}</span>
      </div>
    </template>
  </GcSettingsGroup>
</template>
