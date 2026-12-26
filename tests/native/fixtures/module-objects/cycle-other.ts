import * as cycle from './cycle.js';

export function shrink(it: { side: number }): number {
  return cycle.size({ side: it.side - 1 });
}
const attempt = (run: () => unknown) => {
  try {
    return String(run());
  } catch (error) {
    return String(error);
  }
};
export const results = [cycle.size({ side: 3 }), attempt(() => cycle.area(3)), attempt(() => cycle.early)];
export const late = 5;
