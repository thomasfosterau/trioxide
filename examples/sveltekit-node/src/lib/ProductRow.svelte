<script lang="ts">
  import { dollars, type Product } from "#lib/products.ts";

  let { product }: { product: Product } = $props();
  let isAvailable = $derived(product.stock > 0);
</script>

<tr class={{ unavailable: !isAvailable }}>
  <td><a href="/products/{product.slug}">{product.name}</a></td>
  <td>{dollars(product.price)}</td>
  <td>{isAvailable ? `${product.stock} in stock` : "Sold out"}</td>
  <td>
    {#each product.tags as tag (tag)}
      <span class="tag">{tag}</span>
    {/each}
  </td>
</tr>

<style>
  .unavailable {
    opacity: 0.5;
  }

  .tag {
    margin-right: 0.25rem;
  }
</style>
