<script setup lang="ts">
import { MULTIPLAN_GUIDE as guide } from '@/constants/multiplan'
</script>

<template>
  <section class="multiplan-guide" data-ui="multiplan.guide" :aria-label="guide.title">
    <h3 class="multiplan-guide__title">{{ guide.title }}</h3>
    <ol class="multiplan-guide__steps">
      <li v-for="step in guide.steps" :key="step.id" :data-guide-step="step.id">
        <strong>{{ step.heading }}</strong>
        <span>{{ step.detail }}</span>
      </li>
    </ol>
  </section>
</template>

<style scoped>
.multiplan-guide { display: flex; flex-direction: column; gap: var(--gc-size-8); padding: var(--gc-size-12) var(--gc-size-14); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-panel); color: var(--gc-tx2); font-size: var(--gc-size-12); }
.multiplan-guide__title { color: var(--gc-tx); font-size: var(--gc-size-13); font-weight: 600; }
.multiplan-guide__steps { display: flex; flex-direction: column; gap: var(--gc-size-6); padding-left: var(--gc-size-16); list-style: decimal; }
.multiplan-guide__steps strong { display: block; color: var(--gc-tx); font-weight: 600; }
</style>
