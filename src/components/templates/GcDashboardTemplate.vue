<template>
  <div class="flex min-w-0 flex-col gap-gc-18">
    <div class="flex flex-wrap items-center justify-between gap-gc-12"><slot name="header" /></div>
    <div class="grid min-w-0 grid-cols-1 items-start gap-gc-16 lg:grid-cols-[var(--gc-dashboard-columns)]">
      <section class="min-w-0"><slot name="repositories" /></section>
      <div class="flex min-w-0 flex-col gap-gc-16">
        <slot name="attention" />
        <slot name="connections" />
      </div>
    </div>
  </div>
</template>
