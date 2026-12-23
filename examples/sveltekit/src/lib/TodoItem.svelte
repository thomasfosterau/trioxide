<script lang="ts">
  import type { Todo } from "#lib/todos.ts";

  interface Props {
    todo: Todo;
    ontoggle: () => void;
    onremove: (id: number) => void;
  }

  let { todo, ontoggle, onremove }: Props = $props();
</script>

<li class={todo.done ? "done" : "open"}>
  <label>
    <input type="checkbox" checked={todo.done} onchange={ontoggle} />
    {todo.text}
  </label>
  <button aria-label="Remove {todo.text}" onclick={() => onremove(todo.id)}>×</button>
</li>

<style>
  li {
    display: flex;
    justify-content: space-between;
    padding: 0.25rem 0;
  }

  .done label {
    color: #999;
    text-decoration: line-through;
  }
</style>
