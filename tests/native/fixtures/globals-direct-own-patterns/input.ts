// Patterns with methods of their own: `test` may not be called directly here.

function tested(pattern: any, text: any): string {
  try {
    return String(pattern.test(text));
  } catch (error) {
    return (error as Error).name;
  }
}

export function main() {
  const log: unknown[] = [];
  log.push(tested(/^a/, 'a'), tested(/^a/, 'b'));
  const own: any = /^a/;
  own.test = () => 'mine';
  log.push(tested(own, 'b'));
  const executed: any = /^a/;
  executed.exec = () => ({});
  log.push(tested(executed, 'b'));
  class Never extends RegExp {
    exec() {
      return null;
    }
  }
  log.push(tested(new Never('^a'), 'a'));
  return log.map(String);
}
