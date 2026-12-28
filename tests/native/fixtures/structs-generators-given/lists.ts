export function* map<T, R>(items: Iterable<T>, change: (item: T) => R): Generator<R> {
    for (const item of items) yield change(item);
}

export function* chunks<T>(items: Iterable<T>, size: number): Generator<T[]> {
    let part: T[] = [];
    for (const item of items) {
        part.push(item);
        if (part.length === size) {
            yield part;
            part = [];
        }
    }
    if (part.length > 0) yield part;
}
