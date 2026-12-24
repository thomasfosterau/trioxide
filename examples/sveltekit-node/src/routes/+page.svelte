<script lang="ts">
  let count = $state(0);
</script>

<svelte:head><title>Shop</title></svelte:head>

<h1>Shop</h1>
<button onclick={() => (count += 1)}>Clicked {count} {count === 1 ? "time" : "times"}</button>
