console.log("helpers run");
export const double = (n: number): number => n * 2;
export default function quote(text: string): string {
  return `"${text}"`;
}
