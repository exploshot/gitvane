<template>
  <div class="dashboard-stage">
    <div class="dashboard-content">
      <header class="flex shrink-0 flex-wrap items-center justify-between gap-gc-12 py-gc-4"><slot name="header" /></header>
      <div class="dashboard-grid" :class="{ 'dashboard-grid-with-aside': $slots.attention || $slots.connections }">
        <section class="dashboard-repositories"><slot name="repositories" /></section>
        <div v-if="$slots.attention || $slots.connections" class="dashboard-aside">
          <div v-if="$slots.attention" class="dashboard-attention" :class="{ 'dashboard-attention-with-connections': $slots.connections }"><slot name="attention" /></div>
          <div v-if="$slots.connections" class="dashboard-connections"><slot name="connections" /></div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.dashboard-stage { height: 100%; min-height: 0; display: flex; flex-direction: column; }
.dashboard-content { --gc-dashboard-columns: minmax(0, 1.08fr) minmax(0, 1fr); display: flex; flex: 1; flex-direction: column; gap: var(--gc-size-16); min-height: 0; overflow: auto; padding: var(--gc-size-16); }
.dashboard-grid { display: grid; grid-template-columns: minmax(0, 1fr); align-items: start; gap: var(--gc-size-20); min-width: 0; }
.dashboard-repositories, .dashboard-attention, .dashboard-connections { display: flex; min-width: 0; }
.dashboard-aside { display: flex; flex-direction: column; gap: var(--gc-size-20); min-width: 0; }

@media (min-width: 1024px) {
  .dashboard-grid-with-aside { grid-template-columns: var(--gc-dashboard-columns); }
}

@media (min-width: 1024px) and (min-height: 720px) {
  .dashboard-content { overflow: hidden; }
  .dashboard-grid { flex: 1; min-height: 0; grid-template-rows: minmax(0, 1fr); align-items: stretch; }
  .dashboard-repositories, .dashboard-aside, .dashboard-attention, .dashboard-connections { min-height: 0; }
  .dashboard-repositories { align-items: flex-start; }
  .dashboard-attention-with-connections { max-height: 32%; }
  .dashboard-connections { flex: 1; }
}
</style>
