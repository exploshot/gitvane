<script setup lang="ts">
import { PROGRAMME_GUIDE as guide } from '@/constants/programme'
</script>

<template>
  <section class="programme-guide" data-ui="programme.guide" :aria-label="guide.title">
    <h3 class="programme-guide__title">{{ guide.title }}</h3>
    <ol class="programme-guide__steps">
      <li v-for="step in guide.steps" :key="step.id" :data-guide-step="step.id">
        <strong>{{ step.heading }}</strong>
        <span>{{ step.detail }}</span>
      </li>
    </ol>
  </section>
</template>

<style scoped>
.programme-guide { display: flex; flex-direction: column; gap: var(--gc-size-8); padding: var(--gc-size-12) var(--gc-size-14); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-panel); color: var(--gc-tx2); font-size: var(--gc-size-12); }
.programme-guide__title { color: var(--gc-tx); font-size: var(--gc-size-13); font-weight: 600; }
.programme-guide__steps { display: flex; flex-direction: column; gap: var(--gc-size-6); padding-left: var(--gc-size-16); list-style: decimal; }
.programme-guide__steps strong { display: block; color: var(--gc-tx); font-weight: 600; }
</style>
