<template>
  <div class="flex h-screen overflow-hidden bg-bg text-tx">
    <div class="w-gc-72 shrink-0"><slot name="rail" /></div>
    <div class="flex min-w-0 flex-1 flex-col">
      <div class="h-gc-60 shrink-0"><slot name="topbar" /></div>
      <main class="scz min-h-0 flex-1 overflow-auto px-gc-28 pb-gc-32 pt-gc-26"><slot /></main>
      <div class="h-gc-28 shrink-0"><slot name="statusbar" /></div>
    </div>
  </div>
</template>
