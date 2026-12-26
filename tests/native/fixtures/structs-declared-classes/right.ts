import { Side } from "./side.js";

export class Right extends Side {
  label: string;
  #from: string;
  constructor(name: string) {
    super();
    this.#from = name;
    this.label = name;
  }
  override show(): string {
    return `right ${super.show()} ${this.#from}`;
  }
}
