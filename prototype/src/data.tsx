import { useEffect, useState } from 'preact/hooks'
import {
  ArrowUpRight,
  Check,
  Database,
  Download,
  Pause,
  Play,
  Radio,
  Square,
  SquareTerminal,
} from 'lucide-preact'
import {
  active,
  canStore,
  clientRows,
  customerIds,
  customers,
  defaultSQL,
  markets,
  peerName,
  selectOrders,
  timeLabel,
  writeOrder,
  type Customer,
  type Result,
} from './model.ts'
import { CopyButton, Notice, Status, saveText, useLinks, useStudio } from './ui'
import { PageHeading, WriteButton } from './navigation'
import { PeerSelect } from './locations'

function ResultTable({ result, empty, label }: { result: Result; empty: string; label: string }) {
  return (
    <div class="table-wrap" role="region" aria-label={label} tabIndex={0}>
      <table>
        <thead>
          <tr>
            {result.cols.map((col, i) => (
              <th key={i}>
                <code>{col}</code>
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {!result.rows.length ? (
            <tr>
              <td class="empty" colSpan={result.cols.length}>
                {empty}
              </td>
            </tr>
          ) : (
            result.rows.map((row, j) => (
              <tr key={j}>
                {row.map((v, i) => (
                  <td key={i}>{String(v)}</td>
                ))}
              </tr>
            ))
          )}
        </tbody>
      </table>
    </div>
  )
}
export function ClientOrders({ customer }: { customer: Customer }) {
  const { demo, client, setClient, setSql } = useStudio()
  const { admin } = useLinks()
  const rows = clientRows(demo, client).filter((r) => r.customer_id === customer)
  const paused = !active(demo).some((p) => p.id === client)
  return (
    <section class="panel client-orders">
      <header class="panel-top">
        <h2>{customers[customer]} orders</h2>
        <PeerSelect value={client} onChange={setClient} />
      </header>
      <ResultTable
        label={customers[customer] + ' orders at ' + peerName(client)}
        result={{
          cols: ['id', 'market', 'total', 'status'],
          rows: rows.map((r) => [r.id, r.market, '$' + r.total, r.status]),
        }}
        empty={paused ? 'Peer paused. Pick another location.' : 'No orders visible to this client.'}
      />
      <div class="panel-bottom">
        <button
          class="link"
          onClick={() => {
            setSql("SELECT * FROM orders\nWHERE customer_id = '" + customer + "';")
            admin('sql')
          }}
        >
          Open in SQL editor
          <ArrowUpRight size={15} />
        </button>
      </div>
    </section>
  )
}
const queries = {
  'Customer x': defaultSQL,
  'All orders': 'SELECT * FROM orders ORDER BY id DESC;',
  'EU orders': "SELECT id, customer_id, total FROM orders\nWHERE market = 'EU' ORDER BY total DESC;",
  'Count rows': 'SELECT count(*) FROM orders;',
}
export function SQL() {
  const { demo, client, setClient, sql, setSql } = useStudio()
  const [executed, run] = useState(sql)
  const [draft, setDraft] = useState(sql)
  const [runNumber, bump] = useState(0)
  const submit = (query = draft) => {
    setSql(query)
    run(query)
    setDraft(query)
    bump((n) => n + 1)
  }
  let result: Result | undefined,
    error = ''
  try {
    result = selectOrders(demo, client, executed)
  } catch (e) {
    error = (e as Error).message
  }
  const city = peerName(client)
  const csv = result ? [result.cols, ...result.rows].map((r) => r.join(',')).join('\n') : ''
  const n = result?.rows.length
  return (
    <>
      <PageHeading
        title="SQL editor"
        detail="Switch the client peer to rerun the last query under its residency rules."
      >
        <WriteButton />
      </PageHeading>
      <section class="panel sql-panel">
        <div class="panel-top">
          <h2>
            <Database size={18} />
            orders
          </h2>
          <label class="client-select">
            Client peer <PeerSelect value={client} onChange={setClient} />
          </label>
        </div>
        <div class="example-row">
          {Object.entries(queries).map(([label, query]) => (
            <button key={label} class="bare" aria-pressed={draft === query} onClick={() => submit(query)}>
              {label}
            </button>
          ))}
        </div>
        <div class="query-box">
          <div aria-hidden="true">
            {draft.split('\n').map((_, i) => (
              <span key={i}>{i + 1}</span>
            ))}
          </div>
          <textarea
            aria-label="SQL query"
            spellcheck={false}
            rows={4}
            value={draft}
            onInput={(e) => setDraft(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
                e.preventDefault()
                submit()
              }
            }}
          />
        </div>
        <div class="query-actions">
          <button class="btn primary" disabled={!draft.trim()} onClick={() => submit()}>
            <Play size={15} fill="currentColor" />
            Run query
          </button>
          <CopyButton text={draft} label="Copy SQL" />
          {executed !== draft && <small>Edited since last run</small>}
        </div>
        <details class="sql-help">
          <summary>Supported demo syntax</summary>
          <p>
            Use a single SELECT on orders with a column list, *, or count(*). Add an optional WHERE
            equality, ORDER BY and LIMIT. Create a row with New order.
          </p>
          <p>
            Columns include id, customer_id, market, total, status and origin. This local example does not
            connect to a PostgreSQL server.
          </p>
        </details>
      </section>
      {error ? (
        <Notice warn>{error}</Notice>
      ) : (
        result && (
          <section class="panel results" key={runNumber}>
            <header class="panel-top">
              <h2>Results</h2>
              <span class="query-count" role="status">
                <Check size={15} />
                {n} {n === 1 ? 'row' : 'rows'} at {city}
              </span>
              <button
                class="btn quiet compact"
                onClick={() => saveText('atoll-orders.csv', csv, 'text/csv')}
              >
                <Download />
                CSV
              </button>
            </header>
            <ResultTable
              label={'SQL results at ' + city}
              result={result}
              empty={'No matching rows visible at ' + city + '. Try a different client peer.'}
            />
          </section>
        )
      )}
    </>
  )
}

export function EventFeed({ compact = false }: { compact?: boolean }) {
  const { demo, client, setClient, commit, modal } = useStudio()
  const { admin } = useLinks()
  const [freeze, setFreeze] = useState<number | null>(null)
  const [burst, setBurst] = useState(0)
  const peer = demo.peers.find((p) => p.id === client)!
  const rows = clientRows(demo, client).filter((r) => freeze === null || r.id <= freeze)
  useEffect(() => {
    if (!burst || modal) return
    const timer = setTimeout(() => {
      const customer_id = customerIds[(6 - burst) % customerIds.length]
      const market = markets[burst % markets.length]
      const origin = active(demo).find((p) => canStore(demo.rules, p, { customer_id, market }))!
      const next = writeOrder(demo, origin.id, { customer_id, market }, 22 + burst * 53)
      commit(
        next,
        'Data',
        'Order #' + demo.nextId + ' inserted',
        origin.city + ' · Simulated traffic',
        true,
      )
      setBurst((n) => n - 1)
    }, 960)
    return () => clearTimeout(timer)
  }, [burst, demo, modal])
  return (
    <section class={'panel feed ' + (compact ? 'narrow' : '')}>
      <header class="panel-top">
        <h2>
          <Radio size={18} />
          {compact ? 'Live changes' : 'orders'}
        </h2>
        <Status on={!peer.paused && freeze === null}>
          {peer.paused ? 'Peer paused' : freeze === null ? 'Subscribed' : 'Paused'}
        </Status>
        {compact && (
          <button
            class="bare icon"
            aria-label="Open changefeed"
            title="Open changefeed"
            onClick={() => admin('stream')}
          >
            <ArrowUpRight />
          </button>
        )}
      </header>
      <div class="feed-controls">
        <PeerSelect
          value={client}
          onChange={(v) => {
            setClient(v)
            setFreeze(null)
          }}
        />
        <button
          class={'btn ' + (compact ? 'icon' : '')}
          disabled={peer.paused}
          title={freeze === null ? 'Pause subscription' : 'Resume subscription'}
          aria-label={freeze === null ? 'Pause subscription' : 'Resume subscription'}
          onClick={() => setFreeze(freeze === null ? demo.nextId - 1 : null)}
        >
          {freeze === null ? <Pause size={16} /> : <Play size={16} />}
          {!compact && (freeze === null ? 'Pause' : 'Resume')}
        </button>
        {!compact && (
          <button class="btn" onClick={() => setBurst(burst ? 0 : 6)}>
            {burst ? (
              <>
                <Square size={15} />
                Stop traffic ({burst})
              </>
            ) : (
              <>
                <Radio size={16} />
                Simulate 6 writes
              </>
            )}
          </button>
        )}
      </div>
      {!compact && (
        <p class="feed-info">
          Only permitted events appear here. The simulator sends six orders across the cluster. Pause to
          hold this view, then resume to catch up.
        </p>
      )}
      {!rows.length ? (
        <div class="empty">
          {peer.paused ? 'Choose an active peer to subscribe.' : 'No permitted events yet.'}
        </div>
      ) : (
        <div class="event-list" aria-live="polite">
          {rows.slice(0, compact ? 6 : 30).map((row) => (
            <article class="event" key={row.id}>
              <span class="event-kind">INSERT</span>
              <div class="event-title">
                <strong>Order #{row.id}</strong>
                <span>
                  {customers[row.customer_id]} · {peerName(row.origin)}
                </span>
              </div>
              {!compact && (
                <div class="event-amount">
                  <strong>${row.total}</strong>
                  <span>{row.market}</span>
                </div>
              )}
              <time dateTime={new Date(row.time).toISOString()}>{timeLabel(row.time)}</time>
            </article>
          ))}
        </div>
      )}
      {compact ? (
        <div class="panel-bottom">
          <button class="link" onClick={() => admin('stream')}>
            Open changefeed <ArrowUpRight size={15} />
          </button>
        </div>
      ) : (
        <small class="feed-end">UTC · Showing up to 30 recent permitted events</small>
      )}
    </section>
  )
}
export function Stream() {
  const { admin } = useLinks()
  const { open } = useStudio()
  return (
    <>
      <PageHeading title="Live changes" detail="Subscribe as a client at a specific peer.">
        <WriteButton label="Send a write" />
      </PageHeading>
      <div class="content-grid stream-grid">
        <EventFeed />
        <section class="panel stream-help">
          <SquareTerminal size={26} />
          <h2>Test a subscription</h2>
          <p>
            Start the simulation in Oregon. Switch to Frankfurt to see what a different client receives.
          </p>
          <button class="link" onClick={() => admin('rules')}>
            Inspect residency
            <ArrowUpRight size={15} />
          </button>
          <button class="link" onClick={() => open({ kind: 'connect' })}>
            View client examples
            <ArrowUpRight size={15} />
          </button>
        </section>
      </div>
    </>
  )
}
