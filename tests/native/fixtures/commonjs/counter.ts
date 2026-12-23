let count = 10;
export = {
  start: count,
  next(): number {
    return ++count;
  },
};
