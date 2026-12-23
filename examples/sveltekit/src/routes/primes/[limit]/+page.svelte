<script lang="ts">
  import Stat from "#lib/Stat.svelte";
  import type { PageProps } from "./$types";

  let { data }: PageProps = $props();

  const share = $derived(data.limit === 0 ? 0 : (data.count / data.limit) * 100);
</script>

<svelte:head>
  <title>Primes below {data.limit}</title>
</svelte:head>

<h1>Primes below {data.limit}</h1>

<Stat label="Primes" value={data.count} />
<Stat label="Share" value={Math.round(share * 10) / 10} unit="%" />

<p>
  <a href="/primes/{data.limit * 10}">Ten times more</a>
  <a href="/primes/nonsense">Not a number</a>
</p>
