export interface Settings {
  name: string;
  size: number;
  isNew: boolean;
  tags: string[];
  nested: { code: string };
  missing?: { depth: number };
}
export const settings: Settings;
export function read(name: 'name'): string;
export function read(name: 'size'): number;
export function read(name: 'other'): string | undefined;
export function later(name: 'name'): Promise<string>;
export function rows(count: number): { id: number; name: string; note: string | null }[];
export class Store {
  readonly name: string;
  readonly size: number;
}
export interface Row {
  id: number;
  name: string;
  tags: string[];
}
export function table(count: number, how?: 'frozen' | 'proxy'): Row[];
