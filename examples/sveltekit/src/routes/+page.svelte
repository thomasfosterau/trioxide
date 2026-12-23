<script lang="ts">
  import Stat from "#lib/Stat.svelte";

  let count = $state(0);
  // A number input that is empty is `null`.
  let step = $state<number | null>(1);
  const by = $derived(step ?? 0);
  const doubled = $derived(count * 2);

  function add(direction: number) {
    count += direction * by;
  }
</script>

<svelte:head>
  <title>Count: {count}</title>
</svelte:head>

<h1>Counter</h1>

<button onclick={() => add(-1)}>−{by}</button>
<button onclick={() => add(1)}>+{by}</button>
<button onclick={() => (count = 0)} disabled={count === 0}>Reset</button>

<label>
  Step
  <input type="number" min="1" bind:value={step} />
</label>

<Stat label="Count" value={count} />
<Stat label="Doubled" value={doubled} />
<Stat label="Of a hundred" value={count} unit="%" />

{#if count > 10}
  <p>That is a lot.</p>
{:else if count < 0}
  <p>Below zero!</p>
{/if}
