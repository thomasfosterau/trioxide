// Patterns become functions: loops that never go back, ones that do, and alternatives.

export function year(text: string): string | undefined {
  return /^(\d{4})-\d{2}$/.exec(text)?.[1];
}

export function isName(text: string): boolean {
  return /^[a-z][\w-]*$/i.test(text);
}

export function parts(text: string): string[] {
  return text.split(/\s*(?:,|and)\s*/);
}

export function quoted(text: string): string {
  return text.replace(/"(?:[^"\\]|\\.)*"/g, '');
}

export function beforeLast(text: string): boolean {
  return /[a-z.]+\.b/.test(text);
}

export function usesTheRuntime(text: string): boolean {
  return /(?:a|b)*?c/.test(text) || /(?<=a)b/.test(text);
}

console.log(year('2026-12'), isName('a-b'), parts('a, b and c'), quoted('a"b"'), beforeLast('a.b'), usesTheRuntime('ab'));
