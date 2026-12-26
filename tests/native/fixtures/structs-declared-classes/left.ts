import { Side } from "./side.js";

export class Left extends Side {
  constructor(name: string) {
    super();
    this.start(name.length);
  }
  override show(): string {
    return `left ${super.show()}`;
  }
}
