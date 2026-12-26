// Errors in regular expressions are the program's, although nothing runs these.
export const unused = [/(?<year>\d+)(?<year>\d+)/, /\p{Unknown}/u, /(?<year>\d+)\k<month>/];
if (false) console.log(/a**/);
