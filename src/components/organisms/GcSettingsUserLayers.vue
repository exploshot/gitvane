<script setup lang="ts">
import { onMounted, ref } from 'vue'
import GcSettingsGroup from '@/components/atoms/GcSettingsGroup.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcSegmentedControl from '@/components/atoms/GcSegmentedControl.vue'
import GcSettingsRow from '@/components/molecules/GcSettingsRow.vue'
import { USER_LAYER_COPY as copy, USER_LAYER_PACKAGE_SEPARATOR } from '@/constants/userLayers'
import { useUserLayersStore } from '@/stores/userLayers'

const layers = useUserLayersStore()
const name = ref('')
const packageInput = ref('')
const flakeInput = ref('')
const source = ref<'packages' | 'flake'>('packages')
const sourceOptions = [
  { value: 'packages', label: copy.packagesSource },
  { value: 'flake', label: copy.flakeSource },
] as const

onMounted(() => { void layers.load() })

async function build(): Promise<void> {
  const request = {
    name: name.value.trim(),
    packages: source.value === 'packages'
      ? packageInput.value.trim().split(USER_LAYER_PACKAGE_SEPARATOR).filter(Boolean) : [],
    flakeRef: source.value === 'flake' ? flakeInput.value.trim() : null,
  }
  if (await layers.build(request)) {
    name.value = ''
    packageInput.value = ''
    flakeInput.value = ''
  }
}
</script>

<template>
  <GcSettingsGroup :title="copy.group">
    <p class="gc-settings-description" data-ui="user-layers-disclaimer">{{ copy.unsupported }}</p>
    <GcSettingsRow :label="copy.name" control-id="user-layer-name">
      <GcTextInput id="user-layer-name" v-model="name" variant="settings" :disabled="layers.busy" />
    </GcSettingsRow>
    <GcSettingsRow :label="copy.source">
      <GcSegmentedControl v-model="source" :label="copy.source" :options="sourceOptions" :disabled="layers.busy" />
    </GcSettingsRow>
    <GcSettingsRow v-if="source === 'packages'" :label="copy.packages" :description="copy.packagesHint" control-id="user-layer-packages">
      <GcTextInput id="user-layer-packages" v-model="packageInput" variant="settings" :disabled="layers.busy" />
    </GcSettingsRow>
    <GcSettingsRow v-else :label="copy.flake" :description="copy.flakeHint" control-id="user-layer-flake">
      <GcTextInput id="user-layer-flake" v-model="flakeInput" variant="settings" :disabled="layers.busy" />
    </GcSettingsRow>
    <div class="gc-settings-row">
      <GcButton :disabled="layers.busy || layers.phase === 'loading'" data-ui="user-layer-build" @click="build">{{ copy.build }}</GcButton>
      <GcButton :disabled="layers.busy" data-ui="user-layer-refresh" @click="layers.load">{{ copy.refresh }}</GcButton>
    </div>
    <GcSettingsRow v-if="layers.phase === 'unavailable'" :label="copy.unavailable">
      <GcStatusPill tone="neutral" :label="copy.unavailable" />
    </GcSettingsRow>
    <GcSettingsRow v-else-if="layers.phase === 'ready' && layers.layers.length === 0" :label="copy.empty" />
    <GcSettingsRow v-for="layer in layers.phase === 'ready' ? layers.layers : []" :key="layer.name" :label="layer.name">
      <div class="flex items-center gap-gc-8">
        <GcStatusPill :tone="layer.incompatible || layer.corrupt ? 'danger' : layer.active ? 'success' : 'neutral'"
          :label="layer.incompatible ? copy.incompatible : layer.corrupt ? copy.corrupt : layer.active ? copy.active : copy.installed" />
        <GcStatusPill :tone="layer.unverified ? 'warning' : 'danger'" :label="layer.unverified ? copy.unverified : copy.unavailable" />
        <span>{{ copy.digest }}: {{ layer.sha256 ?? copy.unavailable }}</span>
        <span>{{ copy.bytes }}: {{ layer.bytes ?? copy.unavailable }}</span>
        <span>{{ copy.revision }}: {{ layer.nixpkgsRevision ?? copy.unavailable }}</span>
        <GcButton v-if="!layer.active && !layer.corrupt && !layer.incompatible && layer.unverified" size="compact" :disabled="layers.busy"
          :data-ui="`user-layer-activate-${layer.name}`" @click="layers.activate(layer.name)">{{ copy.activate }}</GcButton>
        <GcButton size="compact" :disabled="layers.busy" :data-ui="`user-layer-remove-${layer.name}`"
          @click="layers.remove(layer.name)">{{ copy.remove }}</GcButton>
      </div>
    </GcSettingsRow>
  </GcSettingsGroup>
</template>
