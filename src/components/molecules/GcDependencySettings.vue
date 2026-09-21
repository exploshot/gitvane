<script setup lang="ts">
import { computed } from 'vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { DEPENDENCY_INTEGRATION_COPY as COPY } from '@/constants/dependencyInsights'
import { useSettingsStore } from '@/stores/settings'

const settings = useSettingsStore()
const enabled = computed(() => settings.loaded && settings.settings.dependencyInsights.onlineScanEnabled
  && !settings.settings.dependencyInsights.offlineOnly)
function toggle(event: Event): void {
  if (!(event.target instanceof HTMLInputElement)) return
  void settings.setDependencyOnlineScan(event.target.checked)
}
</script>

<template>
  <section
    :aria-label="COPY.title"
    class="space-y-gc-8 p-gc-12 text-tx2"
  >
    <h3>
      {{ COPY.title }}
    </h3>
    <label class="flex items-center gap-gc-8">
      <input
        type="checkbox"
        :checked="enabled"
        :disabled="!settings.loaded || settings.busy"
        data-dependency-online-toggle
        @change="toggle"
      >
      {{ COPY.onlineToggle }}
    </label>
    <p
      role="status"
      class="text-tx3"
      data-dependency-online-status
    >
      <GcIcon name="remote" />
      {{ enabled ? COPY.onlineEnabled : COPY.onlineDisabled }}
    </p>
  </section>
</template>
