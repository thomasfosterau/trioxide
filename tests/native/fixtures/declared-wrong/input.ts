// Values that aren't of the types which the program declares. Node goes on with them.
import { text } from './library.js';

const parse = (text: string): any => JSON.parse(text);

function double(value: number): number {
  return value * 2;
}

function shout(text: string): string {
  return text + '!';
}

function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    console.log(String(error));
  }
}

export function main(): void {
  attempt(() => double(parse('"two"')));
  attempt(() => double(parse('null')));
  attempt(() => shout(parse('[1]')));
  attempt(() => {
    const isDone: boolean = parse('0');
    return isDone;
  });
  attempt(() => double(parse('2')));
  attempt(() => ({ name: text('null') }));
  attempt(() => [text('"a"'), text('1')]);
}
