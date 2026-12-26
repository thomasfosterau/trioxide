// Loops over the characters of a string. The compiler keeps characters as code units and indexes as
// integers where it can tell that they are, so this has the cases where it can't.

const TEXTS = ["", "a", "one  two\nthree", "é ü", "日本 語", "a\ud83d\ude00b", "\ud800 \udc00", "x".repeat(40) + " " + "y".repeat(3)];

function hash(text: string): number {
  let h = 7;
  for (let i = 0; i < text.length; i++) h = (Math.imul(h, 31) + text.charCodeAt(i)) | 0;
  return h;
}

function words(text: string): number {
  let count = 0;
  let inside = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === " " || c === "\n") inside = false;
    else if (!inside) {
      inside = true;
      count++;
    }
  }
  return count;
}

function past(text: string): string {
  const seen: number[] = [];
  let i = 0;
  while (i < text.length) {
    i += 2;
    seen.push(text.charCodeAt(i));
  }
  return seen.join();
}

function pairs(text: string): string {
  let out = "";
  let i = 0;
  while (i < text.length) {
    const first = text.charCodeAt(i++);
    const second = text.charCodeAt(i++);
    out += `${first}-${second};`;
  }
  return out;
}

function backwards(text: string): string {
  let out = "";
  for (let i = text.length - 1; i >= -1; i--) out += text[i];
  return out;
}

function below(text: string): string {
  let out = "";
  for (let i = -2; i < text.length; i++) out += `${text.charCodeAt(i)} `;
  return out;
}

function skipping(text: string): string {
  let out = "";
  for (let i = 0; i < text.length; i++) {
    if (text.charCodeAt(i) === 32) {
      i++;
      if (i >= text.length) continue;
      out += `<${text.charCodeAt(i)}>`;
      continue;
    }
    out += text[i];
  }
  return out;
}

function guarded(text: string, at: number): string {
  let i = 0;
  while (i < at) i++;
  if (i >= text.length) return "past";
  const code = text.charCodeAt(i);
  return i < text.length && text.charCodeAt(i) > 100 ? `high ${code}` : `low ${code}`;
}

function kinds(text: string): string[] {
  const found: string[] = [];
  for (let i = 0; i <= text.length; i++) {
    const c = text[i];
    switch (c) {
      case " ":
      case "\n":
        found.push("space");
        break;
      case undefined:
        found.push("end");
        break;
      case "é":
        found.push("accent");
        break;
      default:
        found.push(c >= "a" && c <= "z" ? "letter" : `other ${c}${c.length}`);
    }
  }
  return found;
}

function repeats(text: string): number {
  let count = 0;
  let previous = "";
  for (let i = 0; i < text.length; i++) {
    const c = text.charAt(i);
    const next = text[i + 1] ?? "";
    if (c === next) count++;
    if (c === previous) count += 10;
    previous = c;
  }
  return count;
}

function kept(text: string): string {
  const makers: (() => string)[] = [];
  const counts = new Map<string, number>();
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    makers.push(() => c + i);
    counts.set(c, (counts.get(c) ?? 0) + 1);
  }
  return makers.map((it) => it()).join() + JSON.stringify([...counts]);
}

function moved(text: string): string {
  let i = 0;
  let out = "";
  const step = (): void => {
    i += 3;
  };
  while (i < text.length) {
    step();
    out += `${text.charCodeAt(i)},`;
  }
  return out;
}

function advanced(text: string): string {
  let i = 0;
  let out = "";
  const step = (): number => {
    if (i >= text.length) return -1;
    skip();
    return text.charCodeAt(i);
  };
  const skip = (): void => {
    i += 2;
  };
  for (let code = step(); code === code && code !== -1; code = step()) out += `${code},`;
  return out + i;
}

function shrinking(text: string): string {
  let rest = text;
  let out = "";
  for (let i = 0; i < rest.length; i++) {
    rest = rest.slice(1);
    out += `${rest.charCodeAt(i)}${rest[i]} `;
  }
  return out;
}

function nested(text: string, other: string): number {
  let common = 0;
  for (let i = 0; i < text.length; i++) {
    for (let j = 0; j < other.length; j++) {
      if (text[i] === other[j]) common++;
      if (text.charCodeAt(j) === other.charCodeAt(i)) common += 100;
    }
  }
  return common;
}

function built(size: number): number {
  let text = "";
  for (let i = 0; i < size; i++) text += String.fromCharCode(97 + (i % 26));
  const whole = text + text;
  let sum = 0;
  for (let i = 0; i < whole.length; i++) sum += whole.charCodeAt(i);
  return sum;
}

function either(text: string, stop: string): number {
  let i = 0;
  for (; !(i >= text.length || text.charCodeAt(i) === stop.charCodeAt(0)); i++);
  return i;
}

export function main(): void {
  for (const text of TEXTS) {
    console.log(hash(text), words(text), past(text), pairs(text));
    console.log(JSON.stringify([backwards(text), below(text), skipping(text), shrinking(text)]));
    console.log(guarded(text, 0), guarded(text, 1), guarded(text, 50), kinds(text.slice(0, 9)));
    console.log(repeats(text), kept(text.slice(0, 6)), moved(text), advanced(text), nested(text, "a two"), either(text, " "));
  }
  console.log(built(100));
}
