import { useEffect, useState } from 'preact/hooks'
import {
  ArrowRight,
  CheckCircle2,
  ChevronRight,
  Cloud,
  Compass,
  Crown,
  Database,
  Globe2,
  Radio,
  Search,
  ShieldOff,
  SquareTerminal,
} from 'lucide-preact'
import {
  address,
  CopyButton,
  Dialog,
  ErrorBox,
  Heading,
  label,
  number,
  problem,
  provider,
  rates,
  Spark,
  Tables,
  usePeer,
  type Peer,
  type Table,
  type Row,
} from './common'
import { Postcard } from './Postcard'

function Query({ table, compact = false }: { table: Table; compact?: boolean }) {
  const { client, status, go, browse } = usePeer()
  const fields = [
    ...new Set([...table.exclude.map((e) => e.field), ...(table.shard_by ? [table.shard_by] : [])]),
  ]
  if (!fields.length && table.name === 'orders') fields.push('customer_id')
  const initial = Object.fromEntries(
    fields.map((f) => [
      f,
      table.exclude.find((e) => e.field === f)?.equals ?? (f === 'customer_id' ? 'x' : 'demo'),
    ]),
  )
  const [draft, setDraft] = useState<Record<string, string>>(initial)
  const [values, submit] = useState<Row>(initial)
  const [result, place] = useState<{ group: number; voters: number[]; local: boolean }>()
  const [error, fail] = useState('')
  const [peer, inspect] = useState<Peer>()
  useEffect(() => {
    const stop = new AbortController()
    place(undefined)
    fail('')
    client
      .placement(table.name, values, stop.signal)
      .then((v) => {
        if (!stop.signal.aborted) place(v)
      })
      .catch((e) => {
        if (!stop.signal.aborted) fail(problem(e))
      })
    return () => stop.abort()
  }, [table.name, values, client])
  const rule = table.exclude.filter((x) => values[x.field] === x.equals)
  const count = result?.voters.length
  return (
    <>
      <form
        class="lookup"
        onSubmit={(e) => {
          e.preventDefault()
          submit({ ...draft })
        }}
      >
        {fields.length ? (
          fields.map((k) => (
            <label key={k}>
              {k === 'customer_id' ? 'Customer ID' : k}
              <input
                class="key"
                type="text"
                name={k}
                value={draft[k] ?? ''}
                onInput={(e) => setDraft({ ...draft, [k]: e.currentTarget.value })}
              />
            </label>
          ))
        ) : (
          <span>All rows share one placement.</span>
        )}
        {fields.length > 0 && (
          <button class="secondary">
            <Search />
            Check placement
          </button>
        )}
        {result && (
          <span class="hint">
            Group {result.group} · {count} of {status.peers.length} eligible
          </span>
        )}
      </form>
      <ErrorBox text={error} />
      {result && (
        <>
          <div class="postcards">
            {status.peers.map((p, i) => {
              const eligible = result.voters.includes(p.id)
              const local = p.id === status.node.id
              return (
                <article class="postcard-frame" key={p.id}>
                  <button class="card-top" type="button" onClick={() => inspect(p)}>
                    <Cloud />
                    <h2>{label(p.name)}</h2>
                    <span>{provider(p.provider)}</span>
                    <ChevronRight />
                  </button>
                  <Postcard peer={p} index={i} />
                  <div class="card-copy">
                    <div class="bar">
                      <strong class={'state ' + (eligible ? 'yes' : 'no')}>
                        {eligible ? <CheckCircle2 /> : <ShieldOff />}
                        {eligible ? 'Eligible' : 'No access'}
                      </strong>
                      {local && <span class="badge">This peer</span>}
                    </div>
                    <p>
                      {eligible ? 'Can store and serve matching rows.' : 'No copies or client reads here.'}
                    </p>
                    <button
                      class="link"
                      type="button"
                      onClick={() => (local && eligible ? browse(table.name, values) : inspect(p))}
                    >
                      {local && eligible ? 'View local rows' : 'View placement'}
                      <ArrowRight />
                    </button>
                  </div>
                </article>
              )
            })}
          </div>
          <div class="placement-note">
            <Compass />
            <div>
              <strong>
                {fields.length
                  ? Object.entries(values)
                      .map(([k, v]) => k + ' = ' + JSON.stringify(v))
                      .join(' · ')
                  : table.name}
              </strong>
              <span>
                {rule.length
                  ? rule.length + ' matching exclusion' + (rule.length === 1 ? '' : 's')
                  : 'No matching exclusions'}{' '}
                · {Math.floor(result.voters.length / 2) + 1} votes required for quorum.
              </span>
            </div>
            {compact ? (
              <button class="link" onClick={() => go('residency')}>
                View rules <ArrowRight />
              </button>
            ) : null}
          </div>
          {peer && (
            <Dialog title={label(peer.name)} close={() => inspect(undefined)}>
              <dl>
                <dt>Location</dt>
                <dd>
                  {provider(peer.provider)} · {peer.region}
                </dd>
                <dt>Placement</dt>
                <dd>
                  {result.voters.includes(peer.id)
                    ? 'Eligible voter in group ' + result.group
                    : 'Excluded from group ' + result.group}
                </dd>
                <dt>PostgreSQL</dt>
                <dd>
                  <code>{address(peer, peer.pg)}</code>
                </dd>
                <dt>Console</dt>
                <dd>
                  <code>https://{address(peer, peer.api)}/</code>
                </dd>
              </dl>
              <p>
                {peer.id === status.node.id
                  ? 'This console reads from the selected peer.'
                  : 'Use this peer’s own token on its console to inspect its local rows. Your current token stays here.'}
              </p>
              <div class="actions">
                <CopyButton
                  title="Copy console address"
                  text={'https://' + address(peer, peer.api) + '/'}
                />
                <button class="primary" onClick={() => inspect(undefined)}>
                  Done
                </button>
              </div>
            </Dialog>
          )}
        </>
      )}
    </>
  )
}

export function Overview() {
  const { tables, status, go, history, browse } = usePeer()
  const table = tables.find((t) => t.name === 'orders') ?? tables[0]
  const current = rates(history, 'atoll.rows.written')
  const metrics = status.metrics
  return (
    <>
      <Heading
        title={table?.name === 'orders' ? 'Where do these orders live?' : 'Where do these rows live?'}
        description={'Check where ' + (table?.name || 'your table') + ' can be stored and read.'}
      >
        <button class="secondary" onClick={() => go('sql')}>
          <SquareTerminal />
          SQL editor
        </button>
        {table && (
          <button class="primary" onClick={() => browse(table.name, {})}>
            <Database />
            Browse rows
          </button>
        )}
      </Heading>
      {table ? (
        <Query key={table.name} table={table} compact />
      ) : (
        <p>No tables available yet. Create a table in the SQL editor.</p>
      )}
      <div class="split">
        <article class="panel">
          <div class="bar">
            <h2>Applied writes</h2>
            <button class="link" onClick={() => go('telemetry')}>
              Telemetry <ArrowRight />
            </button>
          </div>
          <div class="reading">
            {current.length ? number(current.at(-1)!) : '…'} <small>rows/s</small>
          </div>
          <Spark points={current} title="Applied rows per second on this peer" />
          <p class="hint">Includes replicated writes · samples every 2 seconds</p>
        </article>
        <article class="panel">
          <div class="bar">
            <h2>{label(status.node.name)} at a glance</h2>
            <Globe2 />
          </div>
          <ul class="lines">
            <li>
              <span>Rows on disk</span>
              <strong>{number(metrics['atoll.rows'])}</strong>
            </li>
            <li>
              <span>Hosted groups</span>
              <strong>{status.groups.length}</strong>
            </li>
            <li>
              <span>Pending operations</span>
              <strong>{number(metrics['atoll.pending'])}</strong>
            </li>
            <li>
              <button class="link" onClick={() => go('changes')}>
                <Radio />
                Subscriptions
              </button>
              <strong>{number(metrics['atoll.subscriptions'])}</strong>
            </li>
          </ul>
        </article>
      </div>
    </>
  )
}
export function Placement() {
  const { table, status } = usePeer()
  return (
    <>
      <Heading
        title="Row residency"
        description="Test the routing rules used by the database before a write reaches the log."
      >
        <Tables />
      </Heading>
      {table && (
        <>
          <Query key={table.name} table={table} />
          <article class="panel">
            <div class="bar">
              <h2>Rules for {table.name}</h2>
              <span class="badge">Provisioned</span>
            </div>
            {table.exclude.length ? (
              <ul class="lines">
                {table.exclude.map((e, i) => (
                  <li key={i}>
                    <code>
                      {e.field} = {JSON.stringify(e.equals)}
                    </code>
                    <strong class="no">
                      Exclude{' '}
                      {[
                        ...e.providers.map(provider),
                        ...e.regions,
                        ...e.peers.map((id) => status.peers.find((p) => p.id === id)?.name),
                      ].join(', ')}
                    </strong>
                  </li>
                ))}
              </ul>
            ) : (
              <p>All peers can store rows from this table.</p>
            )}
            <p class="hint">
              Placement keys are part of the primary key. The preview fixes placement at bootstrap. A change
              requires a planned data migration.
            </p>
          </article>
        </>
      )}
    </>
  )
}
export function Peers() {
  const { status, client, toast, refresh } = usePeer()
  const [group, choose] = useState<number>()
  const [to, target] = useState<number>()
  const [error, fail] = useState('')
  const [busy, wait] = useState(false)
  const current = status.groups.find((g) => g.id === group)
  const name = (id: number | null) => status.peers.find((p) => p.id === id)?.name ?? 'Electing'
  function close() {
    if (!busy) {
      choose(undefined)
      fail('')
    }
  }
  return (
    <>
      <Heading
        title="Peers and replication"
        description="Each group elects its own leader. Every eligible peer accepts client writes."
      />
      <article class="panel">
        <div class="bar">
          <h2>Cluster directory</h2>
          <CopyButton title="Copy cluster ID" text={status.cluster} />
        </div>
        <div class="table-wrap" tabIndex={0} role="region" aria-label="Peer directory">
          <table>
            <thead>
              <tr>
                <th>Peer</th>
                <th>Location</th>
                <th>PostgreSQL</th>
                <th>HTTPS</th>
                <th>Raft</th>
              </tr>
            </thead>
            <tbody>
              {status.peers.map((p) => (
                <tr key={p.id}>
                  <td>
                    {p.name} {p.id === status.node.id && <span class="badge">Connected</span>}
                  </td>
                  <td>
                    {provider(p.provider)} · {p.region}
                  </td>
                  <td>{address(p, p.pg)}</td>
                  <td>{address(p, p.api)}</td>
                  <td>{address(p, p.raft)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </article>
      <div class="section-title">
        <h2>Groups hosted here</h2>
        <span class="hint">Last reported Raft state</span>
      </div>
      <div class="cards">
        {status.groups.map((g) => {
          const lead = g.leader === status.node.id
          return (
            <article key={g.id} class="panel group">
              <div class="bar">
                <h2>Group {g.id}</h2>
                <span class={'badge ' + (lead ? 'yellow' : '')}>
                  {lead ? <Crown /> : null}
                  {g.leader === null ? 'Electing' : lead ? 'Leader' : 'Follower'}
                </span>
              </div>
              <dl>
                <dt>Leader</dt>
                <dd>{name(g.leader)}</dd>
                <dt>Voters</dt>
                <dd>{g.voters.map(name).join(', ')}</dd>
                <dt>Term</dt>
                <dd>{g.term}</dd>
                <dt>Applied / committed</dt>
                <dd>
                  {g.applied} / {g.committed}
                </dd>
                <dt>Data revision</dt>
                <dd>{g.revision}</dd>
              </dl>
              {lead && g.voters.length > 1 && status.role === 'admin' && (
                <button
                  class="secondary"
                  onClick={() => {
                    choose(g.id)
                    target(g.voters.find((id) => id !== status.node.id))
                  }}
                >
                  Transfer leadership <ArrowRight />
                </button>
              )}
            </article>
          )
        })}
      </div>
      {current && (
        <Dialog title={'Transfer group ' + current.id} close={close}>
          <p>
            Ask another voter to coordinate writes. Applications may need to retry requests during the
            election.
          </p>
          <label>
            Target peer
            <select value={to} onChange={(e) => target(Number(e.currentTarget.value))}>
              {current.voters
                .filter((id) => id !== status.node.id)
                .map((id) => (
                  <option value={id}>{name(id)}</option>
                ))}
            </select>
          </label>
          <ErrorBox text={error} />
          <div class="actions">
            <button class="subtle" disabled={busy} onClick={close}>
              Cancel
            </button>
            <button
              class="primary"
              disabled={busy || !to || current.leader !== status.node.id}
              onClick={async () => {
                wait(true)
                try {
                  await client.transfer(current.id, to!)
                  choose(undefined)
                  toast('Transfer requested. Watch the leader and term.')
                  refresh()
                } catch (e) {
                  fail(problem(e))
                } finally {
                  wait(false)
                }
              }}
            >
              Request transfer
            </button>
          </div>
        </Dialog>
      )}
    </>
  )
}
