// Arrays that are only made to give their elements to variables.

const log: string[] = [];

function said<T>(name: string, value: T): T {
    log.push(name);
    return value;
}

function search(list: number[], wanted: number): number {
    let [low, high] = [0, list.length - 1];
    while (low <= high) {
        const middle = (low + high) >> 1;
        if (list[middle]! < wanted) low = middle + 1;
        else high = middle - 1;
    }
    return low;
}

function gcd(a: number, b: number): number {
    while (b) [a, b] = [b, a % b];
    return a;
}

function fibonacci(count: number): number {
    let [a, b] = [0, 1];
    for (let i = 0; i < count; i++) [a, b] = [b, a + b];
    return a;
}

function spiral(grid: number[][]): number[] {
    const out: number[] = [];
    let [top, left, bottom, right] = [0, 0, grid.length - 1, grid[0]!.length - 1];
    while (top <= bottom && left <= right) {
        for (let i = left; i <= right; i++) out.push(grid[top]![i]!);
        top++;
        for (let i = top; i <= bottom; i++) out.push(grid[i]![right]!);
        right--;
        if (top <= bottom) {
            for (let i = right; i >= left; i--) out.push(grid[bottom]![i]!);
            bottom--;
        }
        if (left <= right) {
            for (let i = bottom; i >= top; i--) out.push(grid[i]![left]!);
            left++;
        }
    }
    return out;
}

function divide(a: number, b: number): [number, number] {
    return [Math.floor(a / b), a % b];
}

function minutes(seconds: number): string {
    let [whole, rest] = divide(seconds, 60);
    if (rest >= 30) whole++;
    return `${whole}`;
}

/** The arrays have fewer elements than there are variables, or more, or holes. */
function uneven(): string {
    let [a, b] = [1] as number[];
    let [c] = [2, said("dropped", 3)];
    let [, d] = [4, 5];
    let [e = 6, f] = [undefined as number | undefined, 7];
    let [g, ...rest] = [8, 9, 10];
    b ??= 11;
    a!++;
    c!++;
    return [a, b, c, d, e, f, g, rest.join("-")].join();
}

/** Later elements can't see the variables before them. */
function early(): string {
    const read = () => first;
    try {
        let [before, first] = [said("before", 1), read()];
        return `${before} ${first}`;
    } catch (error) {
        return String(error);
    }
}

function names(): string {
    const [f, g] = [() => 1, function () {}];
    const [h] = [class {}];
    return [f, g, h].map((it) => `"${it.name}"`).join();
}

export const [one, two] = [1, "two"];

export function main() {
    console.log(search([1, 3, 5, 7, 9], 7), search([], 1), gcd(1071, 462), gcd(0.5, 0.2));
    console.log(fibonacci(10), fibonacci(90), minutes(100), minutes(80));
    console.log(spiral([[1, 2, 3, 4], [5, 6, 7, 8], [9, 10, 11, 12]]).join(), spiral([[1]]).join());
    console.log(uneven(), early(), names(), one, two);

    const [x, y, z] = [said("x", 1), said("y", "why"), said("z", null)];
    console.log(x, y, z, log.join());

    var [p, q] = [1, 2];
    var [p, q] = [q, p];
    console.log(p, q);

    let list = [1, 2, 3];
    [list[0], list[2]] = [list[2]!, list[0]!];
    const all: string[] = [];
    for (let [i, j] = [0, list.length - 1]; i < j; i++, j--) all.push(`${list[i]}${list[j]}`);
    const getters: (() => number)[] = [];
    for (let [i, j] = [0, 10]; i < 3; i++, j--) getters.push(() => i * j);
    console.log(list, all, getters.map((it) => it()));

    let [text, flag, nothing] = ["a", false, undefined as string | undefined];
    text += "b";
    flag = !flag;
    console.log(text, flag, nothing);
    [text, nothing] = ["c", text];
    console.log(text, nothing);
}
