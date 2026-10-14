<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { computed } from 'vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import { useFlowWorkspaceContext } from '@/composables/useFlowWorkspace'
import { FLOW_COPY, FLOW_INSPECTOR_COLLAPSED_WIDTH_PX, FLOW_INSPECTOR_WIDTH_PX } from '@/constants/flows'

withDefaults(defineProps<{ title: string; inspector?: boolean }>(), { inspector: true })
const { tab, inspectorOpenByTab } = useFlowWorkspaceContext()
const inspectorOpen = computed(() => inspectorOpenByTab.value[tab.value])
function toggleInspector(): void { inspectorOpenByTab.value[tab.value] = !inspectorOpen.value }
</script>

<template>
  <section class="flow-tab-frame" data-ui="flow.tab-frame" :style="{ '--gc-flow-inspector-width': `${FLOW_INSPECTOR_WIDTH_PX}px`, '--gc-flow-inspector-collapsed-width': `${FLOW_INSPECTOR_COLLAPSED_WIDTH_PX}px` }">
    <GcToolbar :label="title" bordered data-ui="workspace.toolbar">
      <template #start><slot name="toolbar" /></template>
      <template #end><slot name="actions" /></template>
    </GcToolbar>
    <div class="flow-tab-body">
      <main class="flow-tab-main"><slot name="main" /></main>
      <aside v-if="inspector" class="flow-tab-inspector" :class="{ collapsed: !inspectorOpen }"><header class="flow-tab-inspector-header"><GcSectionHeader v-if="inspectorOpen" variant="panel" as="h3" :title="title" /><div class="flow-tab-inspector-actions"><slot v-if="inspectorOpen" name="inspector-actions" /><GcIconButton :label="inspectorOpen ? FLOW_COPY.collapseInspector : FLOW_COPY.expandInspector" :icon="inspectorOpen ? 'panelRightClose' : 'panelRightOpen'" :aria-expanded="inspectorOpen" data-ui="flow.inspector-toggle" @click="toggleInspector" @keydown.enter.prevent="toggleInspector" @keydown.space.prevent="toggleInspector" /></div></header><div v-if="inspectorOpen" class="flow-tab-inspector-content"><slot name="inspector" /></div></aside>
    </div>
  </section>
</template>

<style scoped>
.flow-tab-frame { display: flex; flex: 1; flex-direction: column; min-height: 0; min-width: 0; overflow: hidden; }
.flow-tab-body { display: flex; flex: 1; min-height: 0; min-width: 0; }
.flow-tab-main { display: flex; flex: 1; min-width: 0; min-height: 0; overflow: auto; }
.flow-tab-inspector { display: flex; flex: none; flex-direction: column; width: var(--gc-flow-inspector-width); min-height: 0; border-left: var(--gc-size-1) solid var(--gc-bd); }
.flow-tab-inspector.collapsed { width: var(--gc-flow-inspector-collapsed-width); }
.flow-tab-inspector-header { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); flex: none; min-height: var(--gc-size-48); padding: var(--gc-size-12) var(--gc-size-16); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flow-tab-inspector.collapsed .flow-tab-inspector-header { justify-content: center; padding-inline: var(--gc-size-8); }
.flow-tab-inspector-actions { display: flex; align-items: center; gap: var(--gc-size-4); }
.flow-tab-inspector-content { flex: 1; min-height: 0; overflow: auto; padding: var(--gc-size-16); }
</style>
