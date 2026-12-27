/** The only class of the program with a method `component`. */
export class Renderer {
  #parts: string[] = [];
  depth = 0;
  readonly parent: Renderer | null;

  constructor(parent: Renderer | null = null) {
    this.parent = parent;
  }

  push(text: string): this {
    this.#parts.push(text);
    return this;
  }

  component(body: (renderer: Renderer) => void): void {
    this.depth++;
    const child = new Renderer(this);
    body(child);
    this.#parts.push(`[${this.depth}:${child.text()}]`);
  }

  text(): string {
    return this.#parts.join('');
  }

  async later(body: (renderer: Renderer) => Promise<void>): Promise<string> {
    await body(this);
    return this.text();
  }
}

/** Has methods with common names only, and one that the renderer has too. */
export class Log {
  lines: string[] = [];

  push(text: string): this {
    this.lines.push(text);
    return this;
  }

  note(text: string): string {
    this.lines.push(text);
    return `noted ${text}`;
  }
}

/** Decides itself what its instances are. */
export class Even {
  value: number;

  constructor(value: number) {
    this.value = value;
  }

  static [Symbol.hasInstance](value: unknown): boolean {
    return typeof value === 'number' && value % 2 === 0;
  }

  halved(): number {
    return this.value / 2;
  }
}

/** Overrides a method of the class that is guessed. */
export class Loud extends Renderer {
  override push(text: string): this {
    return super.push(text.toUpperCase());
  }
}
