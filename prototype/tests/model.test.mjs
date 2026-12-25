import { test } from 'node:test'
import assert from 'node:assert/strict'
import {
  initialDemo,
  clientRows,
  writeOrder,
  record,
  coverageError,
  withPause,
  withRule,
  selectOrders,
  restoreSnapshot,
  catalog,
  defaultSQL,
} from '../src/model.ts'
const demo = initialDemo()
const [aws, gcp, azure] = demo.peers.map((p) => p.id)
const row = { customer_id: 'x', market: 'EU' }
test('AWS cannot see, aggregate or create excluded rows', () => {
  assert.equal(clientRows(demo, aws).length, 9)
  assert.equal(
    clientRows(demo, aws).some((r) => r.customer_id === 'x'),
    false,
  )
  assert.equal(selectOrders(demo, aws, defaultSQL).rows.length, 0)
  assert.deepEqual(selectOrders(demo, aws, "select count(*) from orders where customer_id='x'").rows, [[0]])
  assert.throws(() => writeOrder(demo, aws, row, 25), /blocks/)
  assert.equal(selectOrders(demo, gcp, defaultSQL).rows.length, 3)
  assert.deepEqual(clientRows(demo, gcp), clientRows(demo, azure))
})
test('writes, rule changes and additional providers use the same placement test', () => {
  const next = writeOrder({ ...demo, peers: [...demo.peers, catalog[3], catalog[4]] }, azure, row, 98)
  assert.equal(next.orders.length, 13)
  assert.equal(clientRows(next, gcp)[0].total, 98)
  assert.equal(clientRows(next, catalog[3].id)[0].id, 4813)
  assert.equal(clientRows(next, catalog[4].id).length, 9)
  const edited = withRule(next, { ...next.rules[0], excluded: ['Private', 'Azure'] })
  assert.equal(clientRows(edited, aws).length, 13)
  assert.equal(clientRows(edited, azure).length, 9)
  assert.equal(clientRows(edited, catalog[3].id).length, 9)
  assert.equal(clientRows(demo, aws).length, 9)
})
test('cannot orphan a future row by combining rules or pausing peers', () => {
  const extra = withRule(demo, {
    id: 2,
    field: 'market',
    value: 'US',
    excluded: ['Azure', 'GCP'],
    enabled: true,
  })
  assert.match(coverageError(extra), /Kelp Works in US/)
  const paused = withPause(demo, gcp)
  assert.equal(coverageError(paused), '')
  assert.deepEqual(clientRows(paused, gcp), [])
  assert.throws(() => writeOrder(paused, gcp, row, 25), /active peer/)
  assert.throws(() => record(withPause(paused, azure), 'Topology', 'paused', ''), /No active peer/)
  assert.throws(() => withRule(demo, { ...demo.rules[0], id: 2 }), /already exists/)
})
test('unsupported SQL fails closed, projections, sort, count and LIMIT work', () => {
  assert.deepEqual(
    selectOrders(demo, gcp, "SELECT id, total FROM orders WHERE market = 'EU' ORDER BY total DESC LIMIT 2;")
      .rows,
    [
      [4804, 640],
      [4809, 313],
    ],
  )
  assert.deepEqual(selectOrders(demo, aws, 'SELECT count(*) FROM orders').rows, [[9]])
  for (const query of [
    'DROP TABLE orders',
    'SELECT * FROM orders; SELECT * FROM orders',
    'SELECT nope FROM orders',
    "SELECT * FROM orders WHERE customer_id='x' OR 1=1",
    'SELECT * FROM customers',
  ]) {
    assert.throws(() => selectOrders(demo, aws, query))
  }
  assert.throws(() => selectOrders(withPause(demo, aws), aws, defaultSQL), /paused/)
})
test('restores retain current policies and never reuse an order id', () => {
  const after = writeOrder(demo, gcp, row, 25)
  const restored = restoreSnapshot(after, 1)
  assert.equal(restored.orders.length, 9)
  assert.equal(clientRows(restored, aws).length, 7)
  assert.equal(writeOrder(restored, azure, row, 50).orders[0].id, 4814)
})
