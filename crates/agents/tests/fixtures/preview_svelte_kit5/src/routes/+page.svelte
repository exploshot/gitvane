<script>
  import Item from '$lib/Item.svelte'
  let visible = $state(true)
</script>

<button onclick={() => visible = !visible}>Toggle</button>
{#if visible}
  <Item name="first" />
  <Item name="second" />
{/if}
