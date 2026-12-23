<script lang="ts">
  import Card from "#lib/Card.svelte";
  import { add, half, isEven, sum } from "#lib/numbers.ts";

  interface Point {
    x: number;
    label: string;
  }

  const template: Point = { x: 1, label: "first" };
  // State is a deep copy: what it was made from stays as it is.
  let points = $state([template, { x: 2, label: "second" }]);
  let list = $state<string[]>(["a", "b", "c"]);
  let agreed = $state(false);
  let open = $state(true);
  let name = $state("");
  let text: string | null = $state(null);
  let runs = $state(0);

  const total = $derived.by((): number => {
    let total = 0;
    for (const point of points) {
      if (point.x === 100) continue;
      if (point.x > 1000) break;
      total += point.x;
    }
    return total;
  });
  const labels = $derived(points.map((point) => point.label.toUpperCase()));
  const greeting = $derived(name.startsWith("S") ? `Hello, ${name}!` : name || "nobody");

  function move() {
    for (const point of points) point.x += 0.5;
    points = points.map((point) => ({ x: point.x * 10, label: `moved ${point.label}` }));
    points.push({ x: 100, label: "skipped" });
    runs += 1;
  }

  function rotate() {
    const first = list[0] ?? "";
    list = [...list.filter((item) => item !== first), first];
  }

  function log() {
    console.log(`points ${points.length} ${template.x} ${agreed} ${text} é ${0.1 + 0.2} ${-0}`);
    console.log(list.includes("b"));
  }
</script>

<svelte:head>
  <title>{greeting}</title>
</svelte:head>

<Card title="Points" {open}>
  {#each points as point, index}
    <p data-index={index} class={["odd", "even"][isEven(index) ? 1 : 0]}>
      {index + 1}. {point.label}: {point.x} → {half(point.x)}
    </p>
  {/each}
  <Card title={labels.join(", ")} level={2} open={!open || agreed}>inner {total}</Card>
</Card>

<button onclick={move}>Move</button>
<button onclick={rotate}>Rotate</button>
<button onclick={() => list.push(`${list.length}`)}>Push</button>
<button onclick={() => (list = [])}>Clear</button>
<button onclick={() => (open = !open)}>Toggle</button>
<button onclick={() => (text = text === null ? "text" : null)}>Text</button>
<button onclick={log}>Log</button>

<ol>
  {#each list as item (item)}
    <li><input aria-label="note {item}" />{item}</li>
  {:else}
    <li>none</li>
  {/each}
</ol>

<label><input type="checkbox" bind:checked={agreed} /> Agree</label>
<button onclick={() => (agreed = !agreed)}>Flip</button>
<input aria-label="Name" bind:value={name} />
<input aria-label="Text" value={text} title={text} hidden={text === null} />

<p class:agreed class:named={name !== ""}>
  {greeting} {template.x} {runs} {sum()} {add(0.1, 0.2)} {text} {agreed}
  {#if agreed && open}both{:else if agreed || open}one{:else}neither{/if}
</p>
<p>a &amp; b &lt;c&gt;   spaced   {"{braces}"} {1e21} {1 / 3} {-0}</p>

<style>
  .agreed {
    color: rgb(0, 0, 200);
  }
  ol > li {
    padding: 2px;
  }
</style>
