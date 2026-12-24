import { make } from './cyclic.js';

function attempt() {
  try {
    return String(make().value);
  } catch (error) {
    return (error as Error).name;
  }
}

export const early = attempt();
