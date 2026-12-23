<script lang="ts">
  import type { Snippet } from "svelte";
  import { page } from "$app/state";

  let { children }: { children: Snippet } = $props();
  let kept = $state(0);
</script>

<nav>
  <a href="/">Home</a> <a href="/items/7">Seven</a>
  <a href="/items/8">Eight</a> <a href="/items/new">New</a>
</nav>
<main>
  <button onclick={() => kept++}>Kept {kept}</button>
  <code>{page.url.pathname}</code>
  {@render children()}
</main>
