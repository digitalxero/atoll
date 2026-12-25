import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { once } from 'node:events'
import pg from 'pg'

// Always use two fresh TLS sessions against a disposable peer.
const config = {
  host: process.env.PGHOST,
  port: Number(process.env.PGPORT),
  database: process.env.PGDATABASE,
  user: process.env.PGUSER,
  password: process.env.PGPASSWORD,
  ssl: { ca: await readFile(process.env.PGSSLROOTCERT, 'utf8'), rejectUnauthorized: true },
  enableChannelBinding: true,
  connectionTimeoutMillis: 5000,
  query_timeout: 10000,
}
const writer = new pg.Client(config)
const observer = new pg.Client(config)
await Promise.all([writer.connect(), observer.connect()])
try {
  await writer.query('CREATE TABLE node_cases(id bigint primary key, label text, doc jsonb, data bytea)')
  const blob = Buffer.from([0, 1, 255])
  const id = '9007199254740993'
  await writer.query('BEGIN')
  const result = await writer.query(
    'INSERT INTO node_cases VALUES($1,$2,$3,$4) RETURNING id,doc',
    [id, '東京', { emoji: '🌊' }, blob],
  )
  assert.deepEqual(result.rows, [{ id, doc: { emoji: '🌊' } }])
  const select = { name: 'fetch-by-id', text: 'SELECT * FROM node_cases WHERE id=$1', values: [id] }
  assert.equal((await observer.query(select)).rowCount, 0)
  await writer.query('COMMIT')
  for (let call = 0; call < 3; call++) {
    const row = await observer.query(select)
    assert.deepEqual(row.rows, [{ id, label: '東京', doc: { emoji: '🌊' }, data: blob }])
  }
  await assert.rejects(writer.query('INSERT INTO node_cases (id) VALUES ($1)', [id]), { code: '23505' })
  await observer.query('LISTEN atoll_node')
  const notification = once(observer, 'notification', { signal: AbortSignal.timeout(5000) })
  await writer.query("NOTIFY atoll_node, 'live'")
  const [notice] = await notification
  assert.equal(notice.channel, 'atoll_node')
  assert.equal(notice.payload, 'live')
  await observer.query('UNLISTEN *')
  const responses = await writer.query('SELECT 1 AS n; SELECT 2 AS n')
  assert.deepEqual(responses.map((r) => r.rows[0].n), [1, 2])
  console.log('node-postgres verified TLS, typed prepared queries, two-session isolation, LISTEN/NOTIFY and simple query groups')
} finally {
  await Promise.all([writer.end(), observer.end()])
}
