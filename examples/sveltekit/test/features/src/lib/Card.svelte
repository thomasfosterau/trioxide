<script lang="ts">
  import type { Snippet } from "svelte";

  let { title, level = 1, open = true, children }: {
    title: string;
    level?: number;
    open?: boolean;
    children: Snippet;
  } = $props();
</script>

<section data-level={level} class="card level-{level}" class:open>
  <h2>{title}</h2>
  {#if open}{@render children()}{/if}
</section>

<style>
  .card {
    padding: 1px;
  }
  .open h2 {
    color: rgb(0, 100, 0);
  }
  .unused {
    color: red;
  }
</style>
