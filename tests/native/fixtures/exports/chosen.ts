export class Hidden {
  id = 7;
}

export function chosen(): number {
  return new Hidden().id;
}

export const ignored = new Hidden();
