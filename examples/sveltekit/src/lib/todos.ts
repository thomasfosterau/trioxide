export interface Todo {
  id: number;
  text: string;
  done: boolean;
}

export type Filter = "all" | "open" | "done";

export function matches(todo: Todo, filter: Filter): boolean {
  if (filter === "all") return true;
  return todo.done === (filter === "done");
}

export function summary(todos: Todo[]): string {
  let open = 0;
  for (const todo of todos) {
    if (!todo.done) open++;
  }
  if (todos.length === 0) return "Nothing to do.";
  return `${open} of ${todos.length} ${todos.length === 1 ? "todo" : "todos"} left`;
}
