export class Whole {
  size = 3;
}

export const list = [1, 2];
export let level = 0;

export function grow(): void {
  list.push(new Whole().size);
  level += 1;
}
