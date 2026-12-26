import { bound } from './bound.js';
import { declared } from './declared.js';
import { late } from './late.js';
import { siblings } from './siblings.js';

export function main(): void {
  late();
  siblings();
  declared();
  bound();
}
