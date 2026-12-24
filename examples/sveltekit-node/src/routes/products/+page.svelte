<script lang="ts">
  import ProductRow from "#lib/ProductRow.svelte";
  import type { PageProps } from "./$types";

  let { data }: PageProps = $props();
</script>

<svelte:head><title>Products</title></svelte:head>

<h1>Products</h1>
<form><input name="q" value={data.query} aria-label="Search" /></form>

{#if data.products.length > 0}
  <table>
    <tbody>
      {#each data.products as product (product.slug)}
        <ProductRow {product} />
      {/each}
    </tbody>
  </table>
{:else}
  <p>Nothing matches “{data.query}”.</p>
{/if}
