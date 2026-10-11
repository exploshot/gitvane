<script setup lang="ts">
import GcWorkspaceToolbar from '@/components/molecules/GcWorkspaceToolbar.vue'
import { FLOW_INSPECTOR_WIDTH_PX } from '@/constants/flows'

withDefaults(defineProps<{ title: string; inspector?: boolean }>(), { inspector: true })
</script>

<template>
  <section class="flow-tab-frame" data-ui="flow.tab-frame" :style="{ '--gc-flow-inspector-width': `${FLOW_INSPECTOR_WIDTH_PX}px` }">
    <GcWorkspaceToolbar class="flow-tab-toolbar"><div class="flow-tab-toolbar-left"><slot name="toolbar" /></div><div class="flow-tab-toolbar-actions"><slot name="actions" /></div></GcWorkspaceToolbar>
    <div class="flow-tab-body">
      <main class="flow-tab-main"><slot name="main" /></main>
      <aside v-if="inspector" class="flow-tab-inspector"><header class="flow-tab-inspector-header"><h3>{{ title }}</h3><div class="flow-tab-inspector-actions"><slot name="inspector-actions" /></div></header><div class="flow-tab-inspector-content"><slot name="inspector" /></div></aside>
    </div>
  </section>
</template>

<style scoped>
.flow-tab-frame { display: flex; flex: 1; flex-direction: column; min-height: 0; min-width: 0; overflow: hidden; }
.flow-tab-frame :deep(.flow-tab-toolbar) { justify-content: space-between; height: var(--gc-workspace-toolbar-height); padding: var(--gc-size-2) var(--gc-size-12); flex-wrap: nowrap; border: 0; border-bottom: var(--gc-size-1) solid var(--gc-bd); border-radius: 0; background: transparent; box-shadow: none; }
.flow-tab-toolbar-left, .flow-tab-toolbar-actions { display: flex; align-items: center; gap: var(--gc-size-8); min-width: 0; }
.flow-tab-toolbar-left { flex: 1; overflow-x: auto; white-space: nowrap; }
.flow-tab-toolbar-actions { flex: none; }
.flow-tab-body { display: flex; flex: 1; min-height: 0; min-width: 0; }
.flow-tab-main { display: flex; flex: 1; min-width: 0; min-height: 0; overflow: auto; }
.flow-tab-inspector { display: flex; flex: none; flex-direction: column; width: var(--gc-flow-inspector-width); min-height: 0; border-left: var(--gc-size-1) solid var(--gc-bd); }
.flow-tab-inspector-header { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); flex: none; min-height: var(--gc-size-48); padding: var(--gc-size-12) var(--gc-size-16); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.flow-tab-inspector-header h3 { font-size: var(--gc-size-12); font-weight: 650; }
.flow-tab-inspector-actions { display: flex; align-items: center; gap: var(--gc-size-4); }
.flow-tab-inspector-content { flex: 1; min-height: 0; overflow: auto; padding: var(--gc-size-16); }
</style>
