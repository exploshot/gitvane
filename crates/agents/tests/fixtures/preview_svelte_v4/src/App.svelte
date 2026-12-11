<script>
  import Item from './Item.svelte'
  let visible = true
</script>

<button on:click={() => visible = !visible}>Toggle</button>
{#if visible}
  <Item name="first" />
  <Item name="second" />
{/if}
