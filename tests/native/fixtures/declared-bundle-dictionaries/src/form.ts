interface Meta {
  touched: boolean;
}

type Paths<T> = keyof T & string;

export class Form<T> {
  metas: Record<Paths<T>, Meta>;
  timers: Record<'blur' | 'change', number> = { blur: 0, change: 0 };
  listeners: ((state: unknown) => void)[] = [];
  state = { count: 0, open: false };

  constructor(saved: { metas: Record<Paths<T>, Meta> }) {
    this.metas = saved.metas;
  }

  set(field: string, touched: boolean): void {
    this.metas[field as never] = { touched };
    this.state = { count: this.state.count + 1, open: touched };
    for (const listener of this.listeners) listener(this.state);
  }

  clear(field: string): void {
    delete this.metas[field as never];
  }

  time(cause: 'blur' | 'change', at: number): void {
    this.timers[cause] = at;
  }
}

export function put(texts: Record<string, string>, key: string, text: string): string {
  texts[(key + 1).trim()] = text;
  return put.toString();
}
