// Methods of iterators become loops, and iterators that a class writes by hand generators.
class User { constructor(readonly name: string, readonly age: number, readonly active: boolean) {} }
class Stack {
  items: number[] = [];
  [Symbol.iterator](): Iterator<number> { let at = this.items.length; return { next: () => at > 0 ? { value: this.items[--at], done: false } : { value: undefined, done: true } }; }
}
export function total(users: Map<number, User>) { let total = 0; for (const age of users.values().filter((it) => it.active).map((it) => it.age)) total += age; return total; }
export function names(users: Map<number, User>, count: number) { return users.values().take(count).map((it) => it.name).toArray(); }
export function first(users: Map<number, User>) { const [first] = users.values(); return first; }
export function sum(stack: Stack) { let sum = 0; for (const it of stack) sum += it; return sum; }
const users = new Map([[1, new User("a", 2, true)], [2, new User("b", 3, false)]]);
const stack = new Stack(); stack.items.push(1, 2);
console.log(total(users), names(users, 1).length, first(users).name, sum(stack));
