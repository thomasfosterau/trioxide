// Classes whose instances are thrown and reach a module that nothing else connects with this one.
import './handlers.js';

const handlers = globalThis as unknown as Record<string, (reason: unknown) => string>;

class Described {
  constructor(readonly code: number) {}

  describe(): string {
    return `code ${this.code}`;
  }
}

class Titled {
  title: string;
  carrier = 'a name that the compiler uses too';

  constructor(title: string) {
    this.title = title;
  }
}

function caught(run: () => void, handler: string): string {
  try {
    run();
  } catch (error) {
    const shown = handlers[handler]!(error);
    if (error instanceof Titled) return `${shown}, ${error.title}, ${error.carrier}`;
    return shown;
  }
  return 'nothing';
}

export function main(): string[] {
  return [
    caught(() => {
      throw new Described(7);
    }, 'describeReason'),
    caught(() => {
      throw new Titled('first');
    }, 'retitleReason'),
  ];
}
