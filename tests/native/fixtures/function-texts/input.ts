// Functions of JavaScript give their text where a program asks for it, as they are written.
import { texts } from "./texts.js";

export function main(): void {
  for (const text of texts()) console.log(text);
}
