// Fetches each of the URLs in `URLS` and says what came of it.

type Cause = Error & { code?: string };

for (const url of process.env.URLS!.split(' ')) {
  try {
    const response = await fetch(url);
    const text = await response.text();
    console.log(response.status, response.headers.get('x-connection'), text.length, text.slice(0, 200));
  } catch (error) {
    const { name, code, message } = (error as Error).cause as Cause;
    // OpenSSL's messages have its line numbers.
    console.log(name, code, code!.startsWith('ERR_SSL') ? '' : message);
  }
}

export {};
