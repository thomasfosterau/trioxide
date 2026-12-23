<script lang="ts">
  import type { PageProps } from "./$types";

  let { data }: PageProps = $props();
  let clicks = $state(0);
</script>

<svelte:head><title>Item {data.id}</title></svelte:head>

<h1>Item {data.id} ({data.nested.size})</h1>
{#each data.tags as tag}<b>{tag}</b>{/each}
<button onclick={() => clicks++}>Clicked {clicks}</button>
<a href="/items/none">None</a>
<a href="/elsewhere">Elsewhere</a>
<a href="/items/a%20b?query=1">Encoded</a>
