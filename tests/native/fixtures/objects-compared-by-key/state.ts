/** Code whose objects always have the same properties. */
interface Result {
  status: string;
  data: string | undefined;
  count: number;
  isStale: boolean;
}

export function makeResult(step: number): Result {
  return {
    status: step < 2 ? 'pending' : 'success',
    data: step < 3 ? undefined : `data ${Math.floor(step / 2)}`,
    count: step > 5 ? NaN : step >> 1,
    isStale: step === 4,
  };
}

/** As query observers do. */
export function hasChanged(result: Result, previous: Result): boolean {
  return Object.keys(result).some((key) => {
    return result[key as keyof Result] !== previous[key as keyof Result];
  });
}

/** Names what differs. */
export function changes(result: Result, previous: Result): string[] {
  const changed: string[] = [];
  for (const key of Object.keys(result) as (keyof Result)[]) {
    if (result[key] !== previous[key]) changed.push(key);
  }
  return changed;
}

interface Point {
  x: number;
  y: number;
  label: string;
}

/** Two loops, one in the other. */
export function pairs(a: Point): string {
  let text = '';
  for (const one in a) {
    for (const other of Object.keys(a) as (keyof Point)[]) {
      if (one === other) break;
      if (a[one as keyof Point] === a[other]) text += `${one}=${other} `;
    }
  }
  return text;
}

/** What a reducer does, with parts that depend on something. */
export interface State {
  data: string | undefined;
  error: string | null;
  status: string;
  updates: number;
}

export function reduce(state: State, action: { data: string; manual: boolean; times?: number }): State {
  return {
    ...state,
    data: action.data,
    ...(!action.manual && { error: null, status: 'success' }),
    ...(action.times === undefined ? { updates: state.updates + 1 } : { updates: action.times }),
  };
}

export function show(state: State): string {
  const parts: string[] = [];
  Object.keys(state).forEach((key) => {
    const value = state[key as keyof State];
    if (value !== null && value !== undefined) parts.push(`${key}:${value}`);
  });
  return parts.join();
}
