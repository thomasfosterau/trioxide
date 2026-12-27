// The program has no classes, lists or object literals.
const packed = (text: string) => text.replace(/(.)\1*/g, (run, letter: string) => `${run.length}${letter}`);
const unpacked = (text: string) =>
    text.replace(/(\d+)(\D)/g, (_, count: string, letter: string) => letter.repeat(Number(count)));
const marked = (text: string) => text.replace(/b/g, "<$&>");

export function main(): void {
    let total = 0;
    for (let index = 1; index < 5; index++) {
        const text = "aaabccd".repeat(index);
        const short = packed(text);
        console.log(short, marked(short), unpacked(short) === text);
        total += short.length;
    }
    console.log(total);
}
