// A dictionary and an object with other properties go to the same variable. What is assigned to the
// dictionary where nothing but its type is known has to be there for the code that knows it.
interface State {
  count: number;
  total: number;
  open: boolean;
}

const listeners: ((state: unknown) => void)[] = [];

class Form {
  errors: Record<string, string>;
  state: State = { count: 0, total: 0, open: false };
  shown: State | Record<string, string> = this.state;

  constructor(saved: { errors: Record<string, string> }) {
    this.errors = saved.errors;
  }

  step(field: string, text: string): void {
    this.errors[field] = text;
    const { count, total, open } = this.state;
    this.state = { count: count + 1, total: total + 2, open: !open };
    this.shown = this.state;
    for (const listener of listeners) listener(this.shown);
  }
}

export function main(): void {
  const mine: Record<string, string> = { first: 'one' };
  const saved = JSON.parse('{"errors":{}}');
  saved.errors = mine;
  const form = new Form(saved);
  listeners.push((it) => {
    console.log(Object.keys(it as object).join(), JSON.stringify(it));
  });
  form.shown = mine;
  for (const name of ['count', 'open', 'other']) {
    form.step(name, `${name}!`);
    console.log(JSON.stringify(mine), mine.count, mine.first, form.state.count + 1);
  }
}
