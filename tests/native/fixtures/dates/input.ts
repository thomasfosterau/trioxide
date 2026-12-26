// Date in UTC (the test runner sets TZ), parsing, arithmetic, formatting and setters.

export function main() {
  const d = new Date(Date.UTC(2024, 1, 29, 12, 34, 56, 789));
  console.log(d, [d], { d }, String(d.getTime()), d.toISOString(), JSON.stringify({ d }));
  console.log(d.toString(), "|", d.toDateString(), "|", d.toTimeString(), "|", d.toUTCString());
  console.log(d.toLocaleString("en-US"), "|", d.toLocaleDateString("en-US"), "|", d.toLocaleTimeString("en-US"));
  console.log(d.getFullYear(), d.getMonth(), d.getDate(), d.getDay(), d.getHours(), d.getMinutes(), d.getSeconds(), d.getMilliseconds(), d.getTimezoneOffset());
  for (const text of ["2024-02-29", "2024-02-29T01:02", "2024-02-29T01:02:03Z", "2024-02-29T01:02:03.4567+05:30", "2024", "2024-13-01", "2024-02-30", "+012024-01-01", "-000001-01-01", "Feb 3, 2021 4:05 PM", "3 Feb 2021 GMT+2", "2021/02/03", "02/03/2021 10:00", "Thu, 01 Jan 1970 00:00:00 GMT", "Tue Mar 01 2022 10:00:00 GMT+0100 (CET)", "nonsense", ""]) {
    console.log(text, "=>", Date.parse(text));
  }
  // Like ISO's, but not: V8 reads them otherwise, or not at all.
  for (const date of ["1997-3-8", "+001997-3-8", "-001997-3-8", "97-3-8", "1997-03-08"]) {
    for (const time of [" 1:1", " 1:1:1.5", "T1:1", " 11", "T", " 11:19:10-07", "T11:19:10-07", " +07:00", " ", " 11:19:20pm", "T11:19:20 ", " 1:1 GMT+2", ")"]) {
      console.log(date + time, Date.parse(date + time));
    }
  }
  const s = new Date(0);
  s.setFullYear(2023, 0, 31); s.setMonth(1); console.log(s.toISOString());
  s.setDate(0); console.log(s.toISOString());
  s.setHours(25, 61, 61, 1001); console.log(s.toISOString());
  s.setUTCDate(15); s.setUTCMinutes(-1); s.setMilliseconds(5); s.setSeconds(30); console.log(s.toISOString(), s.setTime(5));
  const bad = new Date(NaN);
  console.log(bad, String(bad), bad.getTime(), bad.toJSON(), bad.getFullYear());
  try { bad.toISOString(); } catch (e) { console.log(String(e)); }
  console.log(new Date(2020, 0).getTime(), new Date(99, 0).getFullYear(), new Date(8.64e15 + 1).getTime(), new Date(8.64e15), new Date(-1).toISOString());
  console.log(+d - +new Date(+d - 1000), d > s, d + 1 as any, `${new Date(0)}`, new Date(d).getTime() === d.getTime(), new Date("0")[Symbol.toPrimitive]("number") > 0);
  console.log(typeof Date(), typeof Date.now(), Date.length, new Date(2019, 11, 31, 23, 59, 59) < new Date(2020, 0, 1));
  const days = (a: Date, b: Date) => Math.round((+b - +a) / 864e5);
  console.log(days(new Date("2024-01-01"), new Date("2025-01-01")), [2023, 2024, 1900, 2000].map((y) => new Date(y, 2, 0).getDate()));
}
