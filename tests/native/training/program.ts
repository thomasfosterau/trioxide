let sum = 0;
for (const word of 'a program that is trained'.split(' ')) sum += word.length;
console.log(sum);
// Long enough to be killed while it runs.
const end = Date.now() + 2000;
while (Date.now() < end);
