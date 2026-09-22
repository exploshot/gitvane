<script setup lang="ts">
import type { DefinitionEntry } from '@/constants/definitionList'

withDefaults(defineProps<{
  sectionId: string
  entries: readonly DefinitionEntry[]
  heading?: string
}>(), { heading: '' })
</script>

<template>
  <section class="gc-definitions" :data-definition-section="sectionId">
    <h3
      v-if="heading.length > 0"
      class="gc-definitions-heading"
    >
      {{ heading }}
    </h3>
    <slot name="lead" />
    <dl class="gc-definitions-grid">
      <template
        v-for="entry in entries"
        :key="entry.id"
      >
        <dt
          class="gc-definitions-term"
          :data-definition-term="entry.id"
        >
          {{ entry.label }}
        </dt>
        <dd
          class="gc-definitions-value"
          :data-definition-value="entry.id"
          :data-definition-monospace="entry.monospace === true"
        >
          {{ entry.value }}
        </dd>
      </template>
    </dl>
    <slot name="footer" />
  </section>
</template>

<style scoped>
.gc-definitions {
  display: grid;
  gap: var(--gc-size-6);
  min-width: 0;
}
.gc-definitions-heading {
  margin: 0;
  color: var(--gc-tx3);
  font-size: var(--gc-size-10_5);
  font-weight: 600;
  letter-spacing: var(--gc-section-tracking);
  line-height: var(--gc-line-identity);
  text-transform: uppercase;
}
.gc-definitions-grid {
  display: grid;
  grid-template-columns: minmax(0, var(--gc-definition-label-width)) minmax(0, 1fr);
  align-items: baseline;
  gap: var(--gc-size-4) var(--gc-size-12);
  margin: 0;
}
.gc-definitions-term {
  min-width: 0;
  color: var(--gc-tx3);
  font-size: var(--gc-size-11_5);
  line-height: var(--gc-line-description);
  overflow-wrap: break-word;
}
.gc-definitions-value {
  min-width: 0;
  margin: 0;
  color: var(--gc-tx);
  font-size: var(--gc-size-11_5);
  line-height: var(--gc-line-description);
  overflow-wrap: anywhere;
}
.gc-definitions-value[data-definition-monospace='true'] {
  font-family: var(--gc-font-mono);
  font-variant-numeric: tabular-nums;
}
</style>
