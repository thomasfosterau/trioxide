<script lang="ts">
  import { dollars } from "#lib/products.ts";
  import type { PageProps } from "./$types";

  let { data, form }: PageProps = $props();
</script>

<svelte:head><title>{data.product.name}</title></svelte:head>

<h1>{data.product.name}</h1>
<p>{dollars(data.product.price)}</p>
{#if form}<p role="status">{form.message}</p>{/if}
<form method="POST">
  <input type="number" name="quantity" value="1" aria-label="Quantity" />
  <button>Order</button>
</form>
