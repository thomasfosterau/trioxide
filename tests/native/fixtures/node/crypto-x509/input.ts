// X509Certificate: certificates made with OpenSSL, with every kind of name.

import { X509Certificate, createPublicKey, generateKeyPairSync } from 'node:crypto';

const rich = `-----BEGIN CERTIFICATE-----
MIIFfTCCBGWgAwIBAgIDAKsSMA0GCSqGSIb3DQEBCwUAMIGpMQswCQYDVQQGEwJB
VTEUMBIGA1UECAwLU29tZSwgU3RhdGUxFTATBgNVBAoMDEFjbWUgw5wgKyBDbzEM
MAoGA1UECwwDT25lMQwwCgYDVQQLDANUd28xFTATBgNVBAMMDGhvc3QuZXhhbXBs
ZTEaMBgGCSqGSIb3DQEJARYLYUBiLmV4YW1wbGUxDzANBgNTBAUMBmN1c3RvbTEN
MAsGA1UEDAwEbGluZTAeFw0yNjEyMjQwOTUxMTdaFw0yNjEyMjcwOTUxMTdaMIGp
MQswCQYDVQQGEwJBVTEUMBIGA1UECAwLU29tZSwgU3RhdGUxFTATBgNVBAoMDEFj
bWUgw5wgKyBDbzEMMAoGA1UECwwDT25lMQwwCgYDVQQLDANUd28xFTATBgNVBAMM
DGhvc3QuZXhhbXBsZTEaMBgGCSqGSIb3DQEJARYLYUBiLmV4YW1wbGUxDzANBgNT
BAUMBmN1c3RvbTENMAsGA1UEDAwEbGluZTCCASIwDQYJKoZIhvcNAQEBBQADggEP
ADCCAQoCggEBAJS7fw9lVsLhd74fiYLtATi3EqFJqgD02qik0m/k+rzDg0qjcFqD
9zzNtNS9lV/QOI+LvbUH5KiBA8jFpnP8ofxwFydofS7A5Z3iWQL0R9t+MVedl2ho
l4WvQo19j3yePZ8JgV1noX0LKC2tMT4Bu/VSjTB08SbwhFY2nOsVOStOTfC1pJsr
O0Ti2FBO7N4PGILlqfxjWG+oQuVo66+LttNJFqTE376bOwKg4vXnrRNWOd4xogL6
Hqhs0t9AyXZJD/CwOxGBrKgttQFc8GN6w8N+Uqt2lDXpMw0L9kS+b97tXE3FscOB
pVpO3SH2BK0ASmfLXQyy63YI0+qIlTHmewcCAwEAAaOCAaowggGmMBIGA1UdEwEB
/wQIMAYBAf8CAQEwDgYDVR0PAQH/BAQDAgKEMCIGA1UdJQQbMBkGCCsGAQUFBwMB
BggrBgEFBQcDAgYDKgMEMIG1BgNVHREEga0wgaqCDGhvc3QuZXhhbXBsZYIOKi5o
b3N0LmV4YW1wbGWBC2FAYi5leGFtcGxlhhZodHRwOi8veC5leGFtcGxlL2E/Yj0x
hwR/AAABhxAgAQ24AAAAAAAAAAAAAAABiAMqAwSkIzAhMQswCQYDVQQGEwJBVTES
MBAGA1UECgwJRGlyLCBOYW1loA4GAyoDBKAHDAVvdGhlcoILd2l0aCwgY29tbWGC
BnF1b3RlZDCBhAYIKwYBBQUHAQEEeDB2MCEGCCsGAQUFBzABhhVodHRwOi8vb2Nz
cC5leGFtcGxlL2EwIgYIKwYBBQUHMAGGFmh0dHA6Ly9zZWNvbmQuZXhhbXBsZS8w
IQYIKwYBBQUHMAKGFWh0dHA6Ly9jYS5leGFtcGxlL3gseTAKBgMqAwSCA2ZvbzAd
BgNVHQ4EFgQUaJejulaM7cT0cVCXZdJvmKz98y8wDQYJKoZIhvcNAQELBQADggEB
AHwnud5TB2ZVPkXpAkOyjj+86u4wvL5eSYYBbsQ8y8Q6mGRIP+YzNSGKz6S33Qa5
tuu9po0T9+IfUCVATuFKBJv+OXV23epbTTeHIOWu4iZiWJ7bxiGnOOR8WcnxF/eZ
GCeXGBZil9jpvpDh55JDA7fdB7Fy+YjhEh64gpTBKkUCGQPpeTe/vbye50RfV8PU
IdaA0ltkacOsvcOEz2k+ziGpw6/QtIY8vxHo486xih7jRPyL6lX1QnzgA2JyuOBg
KWRFVCvi4vNtpsL5vHScjlNb25XT2EuI41tG803R+Ton5BbHHlArFv9hjJiTm2Zy
ohpY88nxhahgrWVD90ppkio=
-----END CERTIFICATE-----`;
const signed = `-----BEGIN CERTIFICATE-----
MIIC9DCCAdygAwIBAgIBBTANBgkqhkiG9w0BAQsFADCBqTELMAkGA1UEBhMCQVUx
FDASBgNVBAgMC1NvbWUsIFN0YXRlMRUwEwYDVQQKDAxBY21lIMOcICsgQ28xDDAK
BgNVBAsMA09uZTEMMAoGA1UECwwDVHdvMRUwEwYDVQQDDAxob3N0LmV4YW1wbGUx
GjAYBgkqhkiG9w0BCQEWC2FAYi5leGFtcGxlMQ8wDQYDUwQFDAZjdXN0b20xDTAL
BgNVBAwMBGxpbmUwIBcNNDkwMTAxMDAwMDAwWhgPMjA1MTAyMDMwNDA1MDZaMFYx
CzAJBgNVBAYTAkFVMRUwEwYDVQQKDAx0d28sIHRocmVlL3gxDjAMBgNVBAoMBcOc
bsOvMQowCAYDVQQDDAF4MRQwEgYDVQQDDAtmb28uZXhhbXBsZTBZMBMGByqGSM49
AgEGCCqGSM49AwEHA0IABIXqsOxaMEyscnwUUdO5J+UQ0P6dzCpTXnUZuFI4hkPv
SnRlz0sfPloIyry99Zr7B1sUo4iO24TVNfSdC6ON/SujQjBAMB8GA1UdIwQYMBaA
FGiXo7pWjO3E9HFQl2XSb5is/fMvMB0GA1UdDgQWBBQge8X6UUq9ONwmATm8B7O4
7ohaoTANBgkqhkiG9w0BAQsFAAOCAQEAdyXThS+prTyL02aaTxR88vHw9BmOOHXv
H3Jy12fM3ZXIGKDy/dQyR0Oy+djPL+aqT1I1kYyl8st2P5Puz45NfFdC4kIW9Ftb
eaIzxu0BTV3k1wrWggqLaFTcFeTY8Vmsf5D2S2Rc4e5qYVCDewJBl7p/bgbx0Fqd
XdZxYYLm3wpInZOqt75aiben0SDOSYOtK3tT6LOvrEMgghK3HA83hfR506TLMUFm
2cqSyPYvXu+0SDc8Wzx5AeYId/H3ordViYY7ekL8SgfBW6JdQzRrTXsrsChNnPoT
PGzIiecvQ9vS2HMshxnbCNomkUk3oOBYxFEafhaFKgDg/hznBCr/4Q==
-----END CERTIFICATE-----`;
const negative = `-----BEGIN CERTIFICATE-----
MIH+MIGkAgL/ODAKBggqhkjOPQQDAjAMMQowCAYDVQQDDAFrMB4XDTI2MTIyNDA5
NTEwN1oXDTI3MDEyMzA5NTEwN1owDDEKMAgGA1UEAwwBazBWMBAGByqGSM49AgEG
BSuBBAAKA0IABJHfNYgEaGUiIOEHQkSn7tNk0t8d69m7ZItTSDpGDvqMT5je2tDR
eco+kiJjtckkLBPqGUUDfhOo1+KH96iCWNUwCgYIKoZIzj0EAwIDSQAwRgIhAPZr
QOYRZPyWCpMv3K/JZ5AHqHAI3DCZqMM9axbvgHf7AiEA529mf7N3xHMYlU4B0bes
o7Boe6YABgVeU3Hhiq4y7hc=
-----END CERTIFICATE-----`;
const edwards = `-----BEGIN CERTIFICATE-----
MIHUMIGHAhQmvn0t4Ka0jnup+pVqFEoYPQ444jAFBgMrZXAwDTELMAkGA1UEAwwC
ZWQwHhcNMjYxMjI0MDk1MTA3WhcNMjcwMTIzMDk1MTA3WjANMQswCQYDVQQDDAJl
ZDAqMAUGAytlcAMhAMrRil6WerV5cOBLZ2+1Q3zCO66f9TQ1TmqyV3E4Vz3AMAUG
AytlcANBAGpj8HjN5dBAL34c5L8Ij61N1O/ZUWluKVp0tPLxf1z6Zi/0Kc1Ra4iY
Hix28izYCLNcDqNsCHvBvbutmepjIwk=
-----END CERTIFICATE-----`;
const plain = `-----BEGIN CERTIFICATE-----
MIIBfzCB6QIUN+QIIo9afMqB2Au+0XPOkGq/cAgwDQYJKoZIhvcNAQELBQAwADAe
Fw0yNjEyMjQwOTUxMDdaFw0yNzAxMjMwOTUxMDdaMAAwgZ0wDQYJKoZIhvcNAQEB
BQADgYsAMIGHAoGBAMUALJQhkgXFc87oBRXwUJXrwphNiXAprN2daHD2ae6DNGSw
+AHiGhF3J/m8kri27R7nv71B5AfTJp4ku4cFM/1HPqto00XI5HwDs4dEqK6MdtHq
I+wPoGG4YuhlMdxLUX9aqgB7AmcGc1fCpAyuN8wM7b5+QBgmBGLsv1UDWZGdAgED
MA0GCSqGSIb3DQEBCwUAA4GBAKJP66wKzUOmfy98i269fP0GByT5ycMrJnGkVl1W
m7ZX33uVKSu/od3Ia5JVVtTIZPjm0KgW0jIPGyXBm2t1jN0HcQkZLbnbzhETID0c
8RHVVBGDklumHlMaVHFBu4iZfDOpLdA+tYih7kAdjHM06QI+TxeazjfAht5OjBB6
ANt6
-----END CERTIFICATE-----`;

export function main(): void {
  const certificates = [rich, signed, negative, edwards, plain].map((pem) => new X509Certificate(pem));
  for (const certificate of certificates) {
    console.log(certificate);
    console.log(certificate.toLegacyObject());
    console.log(certificate.ca, certificate.raw.length, certificate.issuerCertificate);
    console.log(certificate.publicKey.asymmetricKeyType, certificate.publicKey.export({ format: 'pem', type: 'spki' }));
    console.log(certificate.verify(certificate.publicKey), JSON.stringify(certificate));
  }
  const [authority, own] = certificates;
  console.log(own.checkIssued(authority), authority.checkIssued(own), authority.checkIssued(authority));
  console.log(own.verify(authority.publicKey), authority.verify(own.publicKey));
  console.log(own.checkPrivateKey(generateKeyPairSync('ec', { namedCurve: 'P-256' }).privateKey));
  console.log(new X509Certificate(own.raw).fingerprint === own.fingerprint, `${own}` === signed + '');
  console.log(new X509Certificate(Buffer.from(`text before\n${signed}\n${rich}`)).serialNumber);
  console.log(createPublicKey(rich).equals(authority.publicKey));

  const hosts = [
    'host.example', 'HOST.example', 'a.host.example', 'a.b.host.example', '.host.example', 'xhost.example', '',
    'custom', '.example', 'quoted', 'with, comma', 'foo.example', 'x', 'xn--a.host.example', 'host.example.', '-a.host.example', 'a_b.host.example', '*.host.example',
  ];
  for (const host of hosts) {
    console.log(host, authority.checkHost(host), own.checkHost(host), [
      authority.checkHost(host, { wildcards: false }),
      authority.checkHost(host, { subject: 'always', multiLabelWildcards: true }),
      authority.checkHost(host, { singleLabelSubdomains: true }),
      own.checkHost(host, { subject: 'never' }),
    ]);
  }
  for (const email of ['a@b.example', 'a@B.example', 'A@b.example', 'b.example', '']) {
    console.log(email, authority.checkEmail(email), own.checkEmail(email), authority.checkEmail(email, { subject: 'never' }));
  }
  for (const ip of ['127.0.0.1', '2001:db8::1', '2001:0DB8:0::0:1', '1:2:3:4:5:6:7::', '::1', '::127.0.0.1']) {
    console.log(ip, authority.checkIP(ip), own.checkIP(ip));
  }

  const attempts: (() => unknown)[] = [
    () => new X509Certificate('x'),
    () => new X509Certificate(1 as never),
    () => new X509Certificate('-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----'),
    () => own.checkHost(1 as never),
    () => own.checkHost('a\0b'),
    ...['127.0.0.01', '127.1', '127.0.0.256', '1::2::3', 'x', ''].map((ip) => () => own.checkIP(ip)),
    () => own.checkHost('a', { subject: 'x' as never }),
    () => own.checkHost('a', { wildcards: 1 as never }),
    () => own.checkIssued({} as never),
    () => own.verify({} as never),
  ];
  for (const attempt of attempts) {
    try {
      console.log(attempt());
    } catch (error) {
      const { name, code, message } = error as Error & { code: string };
      console.log(name, code, message);
    }
  }
}
