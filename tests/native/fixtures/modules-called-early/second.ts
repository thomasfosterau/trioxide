import * as third from './third.js';
import { area, sizes, through } from './first.js';

const attempt = (run: () => unknown) => {
  try {
    return String(run());
  } catch (error) {
    return String(error);
  }
};
const argument = () => {
  throw new Error('evaluated an argument');
};
export const results = [
  attempt(() => area({ side: 3 })),
  attempt(() => sizes([1])),
  attempt(() => sizes(argument())),
  attempt(() => through(1)),
  attempt(() => third.reached()),
];
export const late = 5;
export const other = (n: number) => n + late;
