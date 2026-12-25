import assert from "node:assert/strict";
import test from "node:test";
import { AtollError, Client } from "@digitalxero/atoll";

test("requires one HTTPS origin", () => {
  for (const url of [
    "http://host",
    "https://u:p@host",
    "https://host/foo",
    "file:///dir",
  ]) {
    assert.throws(() => new Client(url, "a".repeat(64)), /HTTPS/);
  }
});

test(
  "live writes and stream recovery",
  { skip: !process.env.ATOLL_URL, timeout: 20000 },
  async () => {
    const db = new Client(process.env.ATOLL_URL, process.env.ATOLL_TOKEN);
    assert.equal((await db.status()).ready, true);
    await assert.rejects(db.checksums("orders"), { code: "42501" });
    if (process.env.ATOLL_TEST_ADMIN) {
      const admin = new Client(
        process.env.ATOLL_URL,
        process.env.ATOLL_TEST_ADMIN,
      );
      const checks = await admin.checksums("orders", [1]);
      assert.equal(checks.algorithm, "atoll-rows-v1");
      assert.equal(checks.groups.length, 1);
      assert.match(checks.groups[0].sha256, /^[a-f0-9]{64}$/);
    }
    assert.ok(
      (await db.tables()).tables.some((t) => t.schema.name === "orders"),
    );
    const key = { customer_id: "sdk-ts", id: 9007199254740993n };
    const row = { ...key, status: "🏝️" };
    await assert.rejects(
      db.write("orders", "upsert", [{ ...row, id: Number(key.id) }]),
      RangeError,
    );
    const signal = AbortSignal.timeout(15000);
    const live = db.changes("orders", { snapshot: true, signal, filter: key });
    let cursor, changed;
    try {
      while (!cursor) {
        const { value } = await live.next();
        if (value.kind === "ready") cursor = value.cursor;
      }
      const requestId = crypto.randomUUID();
      const receipt = await db.write("orders", "upsert", [row], { requestId });
      assert.deepEqual(
        await db.write("orders", "upsert", [row], { requestId }),
        receipt,
      );
      changed = (await live.next()).value;
      assert.equal(changed.request_id, requestId);
      assert.equal(changed.changes[0].rows[0].status, row.status);
    } finally {
      await live.return();
    }
    const replay = db.changes("orders", { cursor, signal, filter: key });
    try {
      assert.deepEqual((await replay.next()).value, changed);
      assert.equal((await replay.next()).value.kind, "ready");
    } finally {
      await replay.return();
    }
    assert.equal((await db.scan("orders", key)).rows[0].id, String(key.id));
    assert.deepEqual(
      (
        await db.sql("SELECT id FROM orders WHERE customer_id=$1", [
          key.customer_id,
        ])
      ).rows,
      [[String(key.id)]],
    );
    await assert.rejects(
      db.write("orders", "insert", [row]),
      (err) => err instanceof AtollError && err.code === "23505",
    );
    const outcome = await db.pipeline(
      ["insert", "upsert"].map((mode) => ({
        table: "orders",
        mode,
        rows: [row],
        request_id: crypto.randomUUID(),
      })),
    );
    assert.equal(outcome[0].code, "23505");
    assert.equal(outcome[1].affected, 1);
    const deleted = await db.transaction([
      { table: "orders", mode: "delete", rows: [key] },
    ]);
    assert.equal(deleted.affected, 1);
    assert.equal((await db.scan("orders", key)).rows.length, 0);
  },
);
