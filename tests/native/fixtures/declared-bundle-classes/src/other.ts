/** Another class of a bundle, whose name the bundler changes. */
export class State {
  #count = 1;

  double(): number {
    return (this.#count *= 2);
  }
}

export function count(state: State): number {
  return state.double() + state.double();
}
