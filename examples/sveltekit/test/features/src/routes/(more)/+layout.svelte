<script lang="ts">
  import type { Snippet } from "svelte";

  let { children }: { children: Snippet } = $props();
  let seen = $state(0);
</script>

<aside>
  <button onclick={() => (seen += 1)}>Seen {seen}</button>
</aside>
{@render children()}
