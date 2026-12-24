// The URLs of blobs.
import { resolveObjectURL } from 'node:buffer';

function attempt(name: string, action: () => unknown) {
  try {
    console.log(name, action());
  } catch (error: any) {
    console.log(name, error.name, error.code, error.message);
  }
}

async function get(url: string, init?: RequestInit) {
  try {
    const response = await fetch(url, init);
    const { status, statusText, ok, type } = response;
    console.log(status, statusText, ok, type, response.url === url, [...response.headers]);
    return await response.text();
  } catch (error: any) {
    return `${error.name}: ${error.message} (${error.cause?.message})`;
  }
}

export async function main() {
  const blob = new Blob(['some ', 'text'], { type: 'text/plain' });
  const url = URL.createObjectURL(blob);
  console.log(/^blob:nodedata:[\da-f]{8}(-[\da-f]{4}){3}-[\da-f]{12}$/.test(url), url === URL.createObjectURL(blob));
  const { protocol, origin, pathname } = new URL(url);
  console.log(protocol, origin, pathname === url.slice(5));

  const found = resolveObjectURL(url)!;
  console.log(found, found === (blob as unknown), await found.text());
  const file = URL.createObjectURL(new File(['a'], 'name'));
  console.log(resolveObjectURL(file), resolveObjectURL(`${file}#hash`));
  console.log(resolveObjectURL('nothing'), resolveObjectURL('blob:nodedata:1'), resolveObjectURL(1 as any));

  console.log(await get(url));
  console.log(await get(file));
  console.log(await get(url, { method: 'POST' }));
  console.log(await get(`${url}?query`));
  for (const range of ['bytes=3-2', 'bytes=-', 'lines=1-2', 'bytes=20-30']) {
    console.log(range, await get(url, { headers: { range } }));
  }
  // undici leaves out the last byte of a range.
  const response = await fetch(url, { headers: { range: 'bytes=5-20' } });
  console.log(response.status, response.statusText, response.headers.get('content-range'), response.headers.get('content-type'));

  URL.revokeObjectURL(url);
  URL.revokeObjectURL('nothing');
  console.log(resolveObjectURL(url), await get(url), await blob.text());
  attempt('create', () => URL.createObjectURL('text' as any));
  attempt('revoke', () => (URL as any).revokeObjectURL());
  console.log(Object.keys(URL).sort());
}
