// Types that only TypeScript has.
export interface Price {
  amount: number;
  currency: string;
  note?: string;
}

const join = (left: string, right: string): string => `${left} ${right}`;

export function format({ amount, currency, note = 'none' }: Price, digits: number = 2): string {
  const parts = { amount, digits };
  amount += 1;
  return join(join(amount.toFixed(digits), currency), note + JSON.stringify(parts));
}

export function guessed(value: unknown): string {
  // A guess, which is wrong here.
  const text = value as string;
  return `${text}` + (text + text);
}
