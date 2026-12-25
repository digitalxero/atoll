# Atoll for TypeScript

Install the npm tarball from the [preview release](https://gitlab.com/digitalxero/atoll/-/releases)
with `npm install ./digitalxero-atoll-0.1.0-preview.1.tgz`. On Node.js, set
`NODE_EXTRA_CA_CERTS` to your peer's CA file **before starting Node**.
In the browser the CA must already be trusted. Use the same HTTPS origin.
Never embed an administrator token in a web bundle.

```ts
import { Client } from "@digitalxero/atoll";

const db = new Client(process.env.ATOLL_URL!, process.env.ATOLL_TOKEN!);
await db.write("orders", "upsert", [{customer_id: "demo", id: 42n, status: "sent"}]);
const page = await db.scan("orders", {customer_id: "demo"});
console.log(page.rows);
for await (const event of db.changes("orders", {snapshot: true})) {
  if (event.kind === "reset") break;
  console.log(event.kind);
}
```

Pass a signal to cancel a stream. Save the cursor **after** applying a ready
or change event and resume with `{cursor}`. On reset or error code 72000
discard the cached table and request a new snapshot. Reuse a caller-supplied
`requestId` only for identical retries within the receipt window. Bigint and
numeric arrive as strings. Use bigint or strings on input to preserve precision.
