export let count = 0;

export function counted(): void {
  count++;
  const step = new Unused(count);
  if (step.half > 5) console.log(step.half);
}

export class Unused {
  half: number;
  constructor(value: number) {
    this.half = value / 2;
  }
}

class Original {
  constructor(readonly name: string) {}
}

export { Original as Renamed };
