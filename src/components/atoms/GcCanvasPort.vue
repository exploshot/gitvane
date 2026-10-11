<template>
  <button type="button" class="canvas-port"><slot /></button>
</template>

<style scoped>
.canvas-port { border-radius: 50%; cursor: crosshair; }
.canvas-port:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
</style>
