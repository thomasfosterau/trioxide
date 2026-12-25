// The reporter for coverage, which only other runners have: compiled programs don't measure it.

import { relative } from 'path';
import { Transform } from 'stream';

function describe(file, directory) {
  const lines = ['TN:', `SF:${relative(directory, file.path)}`];
  const names = file.functions.map(({ name }, index) => name || `anonymous_${index}`);
  file.functions.forEach(({ line }, index) => lines.push(`FN:${line},${names[index]}`));
  file.functions.forEach(({ count }, index) => lines.push(`FNDA:${count},${names[index]}`));
  lines.push(`FNF:${file.totalFunctionCount}`, `FNH:${file.coveredFunctionCount}`);
  file.branches.forEach(({ line, count }, index) => lines.push(`BRDA:${line},${index},0,${count}`));
  lines.push(`BRF:${file.totalBranchCount}`, `BRH:${file.coveredBranchCount}`);
  for (const { line, count } of file.lines.toSorted((a, b) => a.line - b.line)) lines.push(`DA:${line},${count}`);
  lines.push(`LH:${file.coveredLineCount}`, `LF:${file.totalLineCount}`, 'end_of_record');
  return lines;
}

export class LcovReporter extends Transform {
  constructor(options) {
    super({ ...options, writableObjectMode: true });
  }

  _transform({ type, data }, _encoding, callback) {
    if (type !== 'test:coverage') {
      callback(null);
      return;
    }
    let text;
    try {
      const { files, workingDirectory } = data.summary;
      // The name of the test comes once, before the first file.
      const described = files.map((file, index) => describe(file, workingDirectory).slice(index === 0 ? 0 : 1));
      text = files.length === 0 ? 'TN:\n' : `${described.flat().join('\n')}\n`;
    } catch (error) {
      callback(error);
      return;
    }
    callback(null, text);
  }
}
