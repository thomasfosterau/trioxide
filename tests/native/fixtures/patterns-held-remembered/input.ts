// The same where the program asks for the last match.
const PAIR = /(\w)=(\w)/g;
const DIGIT = /(\d)/;
const SPACE = /( )/g;

export function main(): void {
  PAIR.lastIndex = 0;
  const found: string[] = [];
  while (PAIR.test("a=b c=d")) found.push(RegExp.$1 + RegExp.$2 + PAIR.lastIndex);
  console.log(found, RegExp.$1);
  console.log(DIGIT.test("x7y"), RegExp.$1, RegExp.lastMatch);
  const match = PAIR.exec("  e=f");
  console.log(match?.[1], match?.index, RegExp.$2);
  console.log("a b c".replace(SPACE, "-"), RegExp.$1 === " ", DIGIT.exec("none"), RegExp.$1 === " ");
}
