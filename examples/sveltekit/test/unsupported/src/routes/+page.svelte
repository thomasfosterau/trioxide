<script lang="ts">
  import { onMount } from "svelte";
  import Child from "../lib/Child.svelte";
  import { changing, fine, later, rest } from "../lib/util.ts";

  let items = $state([]);
  let found: { text: string } | null = $state(null);
  let list = $state(["a"]);
  let count = $state(0);
  $effect(() => console.log(count));
  onMount(() => {});

  function run() {
    later();
    count = "text".length ? 1 : 2;
    const first = list[0];
    list = [first];
    console.log(rest(1), changing, fine("a"), new Date());
    if (found !== null) console.log(found.text);
    while (true) break;
  }

  async function wait() {
    await fetch("/");
  }
</script>

<svelte:window onresize={run} />

<Child />
<Child name="a" other="b" />
<Child name={1} />

{#await wait()}waiting{/await}
{@html "<b>"}

<div style:color="red" use:action transition:fade onclick={run()}></div>
<select bind:value={count}></select>
<button onclick={wait}>{missing}</button>
{#each list as [first]}{first}{/each}
