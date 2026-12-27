// Properties of what a `catch` caught come from the struct of the class that was thrown.
class ParseError extends Error {
  constructor(
    message: string,
    readonly line: number,
  ) {
    super(message);
  }
}

export function lineOf(text: string): unknown {
  try {
    if (text === '') throw new ParseError('empty', 1);
  } catch (e) {
    const error = e as ParseError;
    return `${error.message} at ${error.line}`;
  }
  return text;
}
