<template>
  <div class="dashboard-stage">
    <div class="dashboard-content">
      <header class="flex shrink-0 flex-wrap items-center justify-between gap-gc-12 py-gc-4"><slot name="header" /></header>
      <div class="dashboard-grid">
        <section class="dashboard-repositories"><slot name="repositories" /></section>
        <div v-if="$slots.attention || $slots.connections" class="dashboard-aside">
          <div v-if="$slots.attention" class="dashboard-attention"><slot name="attention" /></div>
          <div v-if="$slots.connections" class="dashboard-connections"><slot name="connections" /></div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.dashboard-stage { height: 100%; min-height: 0; display: flex; flex-direction: column; }
.dashboard-content { --gc-dashboard-column-min-width: var(--gc-size-392); display: flex; flex: 1; flex-direction: column; gap: var(--gc-size-16); min-height: 0; overflow: auto; padding: var(--gc-size-16); }
.dashboard-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, var(--gc-dashboard-column-min-width)), 1fr)); align-items: start; gap: var(--gc-size-20); min-width: 0; }
.dashboard-repositories, .dashboard-attention, .dashboard-connections { display: flex; min-width: 0; }
.dashboard-aside { display: flex; flex-direction: column; gap: var(--gc-size-20); min-width: 0; }
</style>
