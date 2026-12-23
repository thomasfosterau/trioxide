<script lang="ts">
  import TodoItem from "#lib/TodoItem.svelte";
  import { matches, summary, type Filter, type Todo } from "#lib/todos.ts";

  const filters: Filter[] = ["all", "open", "done"];

  let nextId = 3;
  let todos = $state<Todo[]>([
    { id: 1, text: "Write a SvelteKit app", done: true },
    { id: 2, text: "Compile it to WASM", done: false },
  ]);
  let draft = $state("");
  let filter = $state<Filter>("all");

  const visible = $derived(todos.filter((todo) => matches(todo, filter)));

  function add(event: SubmitEvent) {
    event.preventDefault();
    const text = draft.trim();
    if (text === "") return;
    todos.push({ id: nextId++, text, done: false });
    draft = "";
  }

  function remove(id: number) {
    todos = todos.filter((todo) => todo.id !== id);
  }
</script>

<svelte:head>
  <title>Todos</title>
</svelte:head>

<h1>Todos</h1>

<form onsubmit={add}>
  <input bind:value={draft} placeholder="What next?" aria-label="New todo" />
  <button disabled={!draft.trim()}>Add</button>
</form>

<div role="group" aria-label="Filter">
  {#each filters as name}
    <button aria-pressed={filter === name} onclick={() => (filter = name)}>{name}</button>
  {/each}
</div>

<ul>
  {#each visible as todo (todo.id)}
    <TodoItem {todo} ontoggle={() => (todo.done = !todo.done)} onremove={remove} />
  {:else}
    <li>Nothing here.</li>
  {/each}
</ul>

<p>{summary(todos)}</p>

<style>
  ul {
    padding: 0;
    list-style: none;
  }
</style>
