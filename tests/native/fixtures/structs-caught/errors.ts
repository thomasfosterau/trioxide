export class ParseError extends Error {
  override name = 'ParseError';

  constructor(
    message: string,
    readonly line: number,
    readonly token?: string,
  ) {
    super(message);
  }
}

export function check(text: string): number {
  if (text === '') throw new ParseError('empty', 1);
  if (text.startsWith('!')) throw new ParseError(`unexpected ${text}`, 2, text.slice(0, 1));
  return text.length;
}
