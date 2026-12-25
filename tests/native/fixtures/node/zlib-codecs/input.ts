import { Readable } from 'node:stream';
import * as zlib from 'node:zlib';

const { constants } = zlib;

/** What Node made of the text below, with Brotli and with two levels of Zstandard. */
const fromNode = {
  brotli: Buffer.from(
    'G8AWIio3MYCRGMdCnjgTSm44+0t6iAMQpcze6Pm80DNb+S+A1Knl6GJYimjh8lytYRuHcDYqE8OPfNTJUjF1jeB7/fvf3/++LcAy' +
    'rtKLxMMxo8i4dmI3Bz36+jyXDvJiS/rhKzCFUscmufbpgJuvEdRgNlVwlqmW5tlz3M3Q4W697qAxRlJXLjBpJMB2caLj236JEA5P' +
    '0K1wN6attGNbOfvpmj2vLXSDVXSCL45JlHy2xDkdYOelgQLsSpHc2HQncW0Zd46+8+x91ZCFFZTNNaaRBNr2uSSdzr5XCAl4iJ7F' +
    'eU20HLH3wBXruLsvBeJgCJ0qx4/NA3mefeAe61f/4z2LBHEwhXK52HSQEbs0l1fvMrwXWAEWUh1OMu2TQNvI1ei146uALKym5vEc' +
    'sxkS13bnGusl0+sKBZiGAriLOZF8NtGF03fktxXoBtsemWM6QyfmrLpu9FbNm4DFwUTKxyXmnATYNK5A77W8SGiM3VFcLmPmyM5j' +
    'q12W3qJ92VCDjSiQ22eSpI4tdAn6pu59FuTFaBrhPTDFkmtTXBy9SH1TwAjkMRgWtYtwcfRb+eV7uVCMHWiEl2bySkv74lagNwyv' +
    'DiRh+yiQG5kaybYVLktvHV/zYA5uBsXl7kxjibRdXYFeTXoB0AVPKB8nmnAyYbfiutG7/fEzB3RIR+ZYTTdSZSfc4ugVm5cPSvAc' +
    'BXAaUyBdbaRrrPeuvLhQBufQzsPVJksqbLar0TtqXyC0D5OoDheaBBmyn+Xy6qW7NwJ7gMWUyykmjoTYKcf6oD4PAJmUF2HiSIrN' +
    'dcX6ffjVeyOwNMxLLfnFrEAKbR2XpHdfeIHQCGsomytMllTb5rk5+i8jvrjQHTamSO5qCiSNDXBdVNLLB4kYjiZ4K6YbaXvWnCO1' +
    'P37mQLEbquIJsziSaPO5EnXNC4A0WEBdOdI0lu5sXFdG36e8nQeqMYsqONvUSCMb6NqnV2pfHSjEBBrizzJ5JdqOuD3QG3cvF1Iw' +
    'DoXwlGEB6znQx/UpLALjUArnmmLpYEfc0v76AQ==',
    'base64',
  ),
  zstd: Buffer.from(
    'KLUv/WDBFR0qAOZiPhOwV9IBfQQxSSD2JnuTlHQhjgwCRQBGADAAQ4TEtVDQJjwIEjVDQ2MbWTai1oXs8LBkiEaQESLEaoXQqbkE' +
    'tzD2k5qzxQ7H3DUiMaPEzCKK2aXYAELAwEFACBAwICgIb7YZFkZYWJgIO8ywsLAqqgolVVU1VSRo0JCQoEkaBapBY4wZImPEeMyx' +
    'EUYNzZgZGTFPObMJU0JDxIiIkEWaVBCp6TGmAqqqqqrqqq6qWqqqOtWpa5DUoBq8VhPbwrbNxjb3xMZotdretm1727aao7lttW2y' +
    'BQBV////////////////////////////////q6qqqqqqqqqqaoMTqJLDdfsGogsShEEwCqUfEkDxeC31hXR6zt8e6DJDZ4aO3XNj' +
    'ziWT5sRu7nlzPG+ur+aygHM3P9c0dMXQuUEnAF3X5zKfe35uN+iex3OpzyE/JzF0qQTdHOj2oUuH7jp0CegoQKcOXTh036HLPFfh' +
    'ufXPFSB0nqHzFugqCXT70M1D1x66K+gCoOOEThy69NB9PRfxXOdzm27nNofuBR0zEQ7d2kGXG7pk6GaeK3xO+znJoeuE7gZ0t9A9' +
    'Qjf9O7eBnbMCHUnoNAhdxAydFzrO8txJ5pzzc06HjgjdEHTqbeeaoduGjio7JwWdstCRoRvZnGN8Tuw5pc9lZOjUn2N+7uS5LqHD' +
    'BgZV0N39HH3n7NOcaJrzv7nXzfG8ORzgnCHPcQ1dELr+0GlAd+I5xOc2n9sfut95LoznMhQNVyp0+xs6OuhwoJOFzha6z9C5QCcA' +
    'Ojt04ro3r5+jeE7guZUPHR06pBm6qwVdDnTs0AFC5wydC+gmoOuETh265ee4PJfhuZ3QpUN3HbrM4gCd3ocuC3QYDYHOWKmMTvjc' +
    '4aif24fE0DVxAN1HTLRMQdAJkQJdqgGhEyYaunVhZENAc2jjQ8e2fehQmE3Oeu25kmt/7uOngy4UyYUjmQvQPWQeuqgqhq7OaFGj' +
    'l00ZCoCuKqMeBnQI+/+cBdvMi649DDl0boD8nLhYPhdGBOHbiaATUyjQhWwZOs4Zv/xiS7a5nK5nOWQrF93k9kYuljqJOlRtUB/3' +
    'lymMy81gcadZEneZnXDaDC7jJIocEnB3ZN43RgTvbXExULx9/LuVuUiEfnRu48KtHF3dVttqYtsVp68tkkajrcGzEXkD2SoCC2E7' +
    'ivKvRSGE3h4q14yU6NbOUNYIZjUa4LNqYZZWamLRZtSCWtppIsFrpoXV8tJE4YlIC+BhoxleH9ruxA9aWqKxT/+z1BRimX2d6UDO' +
    '2NlMizRLwnJmi6hjVk6ylo1CX9m100BIShmqpZMJJq5kJNwDe3HIcBDosSbhHYMDvLGk+maMu1isnVVsT9YNwNdhUUnWMJ5W2AxI' +
    'LSxKkBNWajCaMi1Y0SoG9iAJwGJz/K9Cv2g5dF8Fh8jXCvfyKF7yCuNlQq3v6uC7iFZJRVGsKhIsSnGtNPh+04Yg5tCVnkbUg/bU' +
    'DlIAnYDDCqpBt3B2LeGCuUCWjxL3RjnvWtMo3nhcKscqpOu6ygTWesLxF6jhfjn4PWlcUrSpr0Ljp4i7FFW/Us6h6LgEpQIwJjOl' +
    'Aj1SrdW5lCy5WnohMwJJDnBZ6yPvOWXM/jLFwwe+9qeh4XEyD5t2ItKnp/B2C8FpJYHFA2PTpLBSCECvCUqlIiGTJlTTxhc4QKtv' +
    'GUa4niWG9LWmTDV2VajzKRnOyHbySX9hqkhDSuLt4DcSCzL6ylwUlK/oKzMxUeq6BLghxLyboF0VtmCihlSD4GU7QGyAAU8b5QAH' +
    'adY3H7ZvBQ==',
    'base64',
  ),
  best: Buffer.from(
    'KLUv/WTBFb0cADpXvAkRsFdyfQQxSSD2roiI1IU4MgiaAJUAlQAKYZGVh9onUQpaTFS64CXuO+U5T1eYqSjC5XZ4zdMZZjq9SILv' +
    'HG1wE7UH8QwpIWI67U9basaqEyJ4RPyIXcR1N45Mlxkujcgf0o8W9eTMoolgx4QwwvEJW8rhJ9IYKp3LJaSb1jvCbbVEAmPji0Tw' +
    'O2arYbuP6LBpQggZnu8Wy8Wi6oI4Eulj+tNeL84qAYSAgYOAECBgQFAQ2keUEItH3ZWUrNc0hJ0znswVM5961AkcbaqZMNeIJ3KG' +
    'TC+9RVIhpZtEJRFkE6LEHuF5kI4QjYlBLz6KNoRmzso78eBffL+P8SJ7rW/hI2NdbIalW+y/ltLjLJIfzJlapBNRxxsuo3WwE6tF' +
    '5YR+KBKOQel581JKpDnq4kjgNqtlIrHY53vSBXOdjdU0Ye3oI6JD0wOdGAIlM73MNOb8eJ6rM5xupAlhNFKRCbkunuWsTCn9RCJh' +
    'kG4iKhERe4iOveFhkIsQiikEPf/I27jmZ/1OH8zL7uuxcJFxLd7CI7dum7VEy/zL0uBxKpI+ynkt7kTrYGNlqI7QiaFFyAn+FJlj' +
    'KSU/XkQp0JzpspHY9tWeSBfj/E204LDOiBVpQu31sehqokJMpOQJAQDTCUPy3tOe9HZpwnQkIfRaLoo3OSXTIP2ERIIR3SPqiMYY' +
    '4mJXeEKQ8xDyKU7/H7/tNTy7d/TgcBn74lhY5K7trR6h9dmUpWCZ/lJpdHxF7lsOa1knVEdoDBlCR3DitJic8qRoHEVp4GcXmRQz' +
    'P90b6Tau3kS0WJg/ElFwqHOxlqZqqc9ES1NQiCHFE/tFhy4YXYMeqCII9e0bIueQjQMSgEDzx4q9WKhpbsBuge/wxJnQLhxqTILs' +
    'pIQH6pbjmzxSkFvSAlzkNgmsgRa3BlIeg8uWXAO2WQbiDyb4eEceTBpI5ctg0Nbp2hQuhB92AwN2NmIKegxvUNK5QlnLh906cEb9' +
    'QFb5BzShWqUHg76UJOqPcnKLrCIekk2++M4FDPCAYO8qNmb2qlA8QrBo8uEfcB2BCvlgUekZ3vOBVFvAWoTJ9DnZWqg+8+RE7EAb' +
    'VAlDIiaR/XJavpG/MOH4//989s5nR8KgGJ1h0/3NA4lKW7g+jDMTEamh9N5Sy995+9wfwPwZvhjzDTAD3B3vevuOQa/Hk16g+ozu' +
    'I+yepZxmMJDm4kiCwocLFz7kJIRCDVUohPUiWiuJRuix',
    'base64',
  ),
};
const text = Array.from({ length: 400 }, (_, i) => `line ${(i * i) % 97} of ${i}\n`).join('');

function attempt(name: string, run: () => unknown): void {
  try {
    console.log(name, run());
  } catch (error) {
    const { name: kind, message, code, errno } = error as NodeJS.ErrnoException;
    console.log(name, kind, message, code, errno);
  }
}

const joined = (...parts: Uint8Array[]) => Buffer.concat(parts);
const isText = (bytes: Uint8Array) => Buffer.from(bytes).toString() === text;

function brotli(): void {
  const { brotliCompressSync: compress, brotliDecompressSync: decompress } = zlib;
  attempt('node', () => isText(decompress(fromNode.brotli)));
  const every = [
    {},
    { [constants.BROTLI_PARAM_QUALITY]: 0 },
    { [constants.BROTLI_PARAM_QUALITY]: 5, [constants.BROTLI_PARAM_LGWIN]: 16 },
    { [constants.BROTLI_PARAM_MODE]: constants.BROTLI_MODE_TEXT, [constants.BROTLI_PARAM_SIZE_HINT]: text.length },
    { [constants.BROTLI_PARAM_DISABLE_LITERAL_CONTEXT_MODELING]: true },
  ];
  console.log(every.map((params) => isText(decompress(compress(text, { params } as never), { chunkSize: 100 }))));
  const small = compress('hello');
  attempt('empty', () => decompress(compress('')).length);
  attempt('junk after', () => decompress(joined(small, Buffer.from('xx'))).toString());
  attempt('text', () => decompress('hello world'));
  attempt('cut', () => decompress(small.subarray(0, 4)));
  attempt('nothing', () => decompress(''));
  attempt('parameter', () => compress('a', { params: { 99: 1 } }));
  attempt('parameter type', () => compress('a', { params: { 1: 'x' } } as never));
  attempt('most', () => decompress(fromNode.brotli, { maxOutputLength: 9 }));
}

function zstd(): void {
  const { zstdCompressSync: compress, zstdDecompressSync: decompress } = zlib;
  attempt('node', () => [isText(decompress(fromNode.zstd)), isText(decompress(fromNode.best))]);
  const every = [
    {},
    { [constants.ZSTD_c_compressionLevel]: 1 },
    { [constants.ZSTD_c_compressionLevel]: 12, [constants.ZSTD_c_checksumFlag]: true },
    { [constants.ZSTD_c_compressionLevel]: 22 },
    { [constants.ZSTD_c_compressionLevel]: -5, [constants.ZSTD_c_contentSizeFlag]: false },
    { [constants.ZSTD_c_windowLog]: 12, [constants.ZSTD_c_strategy]: constants.ZSTD_btopt },
    { [constants.ZSTD_c_enableLongDistanceMatching]: 1 },
  ];
  console.log(every.map((params) => isText(decompress(compress(text, { params } as never), { chunkSize: 100 }))));
  const small = compress('hello', { params: { [constants.ZSTD_c_checksumFlag]: 1 } });
  attempt('small', () => compress('hello').toString('hex'));
  attempt('empty', () => decompress(compress('')).length);
  attempt('size', () => decompress(compress('hello', { pledgedSrcSize: 5 } as never)).toString());
  attempt('junk after', () => decompress(joined(small, Buffer.from('junk'))).toString());
  attempt('text', () => decompress('hello world'));
  attempt('nothing', () => decompress('').length);
  const changed = Buffer.from(small);
  changed[changed.length - 1] ^= 1;
  attempt('sum', () => decompress(changed));
  const dictionary = Buffer.from('hello world this is a dictionary');
  const known = compress('hello world', { dictionary } as never);
  attempt('dictionary', () => decompress(known, { dictionary } as never).toString());
  attempt('no dictionary', () => decompress(known));
  attempt('parameter', () => compress('a', { params: { 1005: 1 } }));
  attempt('unknown parameter', () => compress('a', { params: { 5: 1 } }));
  attempt('parameter range', () => compress('a', { params: { [constants.ZSTD_c_windowLog]: 99 } }));
}

export async function main(): Promise<void> {
  brotli();
  zstd();
  const pairs = [
    [zlib.createBrotliCompress(), zlib.createBrotliDecompress()],
    [zlib.createZstdCompress(), zlib.createZstdDecompress()],
  ] as const;
  for (const [compress, decompress] of pairs) {
    const parts: Buffer[] = [];
    for await (const part of Readable.from([text, text, 'end']).pipe(compress).pipe(decompress)) parts.push(part);
    console.log(joined(...parts).toString() === `${text}${text}end`, compress.bytesWritten);
  }
  for (const [stream, whole] of [
    [zlib.createBrotliCompress(), zlib.brotliDecompressSync],
    [zlib.createZstdCompress(), zlib.zstdDecompressSync],
  ] as const) {
    stream.write('flushed');
    await new Promise<void>((resolve) => stream.flush(() => resolve()));
    const first = stream.read() as Buffer;
    stream.end(' and ended');
    const parts = [first];
    for await (const part of stream) parts.push(part);
    console.log(first.length > 7, whole(joined(...parts)).toString());
  }
  zlib.brotliCompress('later', (_, bytes) =>
    zlib.brotliDecompress(bytes, (error, result) => {
      console.log(error, result.toString());
      zlib.zstdCompress('later', (_, packed) =>
        zlib.zstdDecompress(packed, (problem, unpacked) => console.log(problem, unpacked.toString())),
      );
    }),
  );
}
