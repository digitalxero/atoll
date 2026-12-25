import { useEffect, useRef, useState } from 'preact/hooks'
import {
  CheckCircle2,
  ChevronDown,
  Database,
  Eye,
  Filter,
  Pause,
  Play,
  Plus,
  Radio,
  RefreshCw,
  Save,
  Trash2,
  X,
} from 'lucide-preact'
import type { Change, Mode, Scan, SqlResult } from '../../clients/typescript/src/index'
import {
  CopyButton,
  Dialog,
  ErrorBox,
  Grid,
  Heading,
  Tables,
  number,
  pretty,
  problem,
  usePeer,
  type Row,
  type Table,
} from './common'

function parseObject(s: string): Row {
  const obj = JSON.parse(s)
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) throw new TypeError('Enter one JSON object')
  return obj
}
function keyOf(table: Table, row: Row) {
  return Object.fromEntries(table.primary_key.map((k) => [k, row[k]]))
}
function blank(t: Table) {
  return Object.fromEntries(
    t.columns
      .filter((c) => c.default === null)
      .map((c) => [
        c.name,
        c.nullable
          ? null
          : c.type === 'boolean'
            ? false
            : c.type === 'jsonb'
              ? {}
              : c.type.endsWith('array')
                ? []
                : ['smallint', 'integer', 'double', 'real'].includes(c.type)
                  ? 0
                  : ['bigint', 'numeric'].includes(c.type)
                    ? '0'
                    : '',
      ]),
  )
}
function RowEditor({
  table,
  row,
  revisions,
  close,
  changed,
}: {
  table: Table
  row?: Row
  revisions: Record<string, number>
  close: () => void
  changed: () => void
}) {
  const { client, status, toast } = usePeer()
  const writable = status.role !== 'reader'
  const [text, edit] = useState(pretty(row ?? blank(table)))
  const [mode, choose] = useState<Mode>(row ? 'update' : 'insert')
  const [error, fail] = useState('')
  const [pending, wait] = useState(false)
  const [review, prepare] = useState<{ record: Row; group: number; expect?: number; id: string }>()
  const check = async () => {
    wait(true)
    fail('')
    try {
      const record = mode === 'delete' ? keyOf(table, row!) : parseObject(text)
      if (row && pretty(keyOf(table, row)) !== pretty(keyOf(table, record)))
        throw new Error('The primary key cannot change. Insert a new row instead.')
      const plan = await client.placement(table.name, record)
      if (!plan.local) throw new Error('This peer cannot store this row. Choose an eligible peer.')
      const expect = row ? revisions[plan.group] : undefined
      if (row && expect === undefined) throw new Error('Refresh the table before editing this row.')
      prepare({ record, group: plan.group, expect, id: crypto.randomUUID() })
    } catch (e) {
      fail(problem(e))
    } finally {
      wait(false)
    }
  }
  const apply = async () => {
    if (!review) return
    wait(true)
    fail('')
    try {
      const receipt = await client.write(table.name, mode, [review.record], {
        requestId: review.id,
        expect: review.expect,
      })
      toast(
        number(receipt.affected) +
          ' row affected · group ' +
          receipt.group +
          ' · revision ' +
          receipt.index,
      )
      changed()
      close()
    } catch (e) {
      fail(problem(e))
    } finally {
      wait(false)
    }
  }
  return (
    <Dialog
      title={
        (review ? 'Confirm ' + mode : row ? (writable ? 'Edit row' : 'View row') : 'Insert row') +
        ' · ' +
        table.name
      }
      close={() => {
        if (!pending) close()
      }}
    >
      {review ? (
        <>
          <p>
            Commit to group {review.group} through <b>{status.node.name}</b>.{' '}
            {review.expect !== undefined
              ? 'The operation will fail if this group has changed since you loaded the row.'
              : ''}
          </p>
          <pre tabIndex={0}>{pretty(review.record)}</pre>
          <p class="hint">
            Request ID <code>{review.id}</code>
          </p>
        </>
      ) : (
        <>
          <label>
            Row JSON
            <textarea
              class="editor"
              value={text}
              readOnly={!writable}
              rows={10}
              spellcheck={false}
              onInput={(e) => edit(e.currentTarget.value)}
            />
          </label>
          <p class="hint">
            Primary key <code>{table.primary_key.join(', ')}</code>. Use strings for bigint and decimal
            values.
          </p>
          {row && writable && (
            <label class="check">
              <input
                type="checkbox"
                checked={mode === 'delete'}
                onChange={(e) => choose(e.currentTarget.checked ? 'delete' : 'update')}
              />
              Delete this row
            </label>
          )}
        </>
      )}
      <ErrorBox text={error} />
      <div class="actions">
        <CopyButton text={text} title="Copy JSON" />
        {review ? (
          <button
            disabled={pending}
            class="subtle"
            onClick={() => {
              prepare(undefined)
              fail('')
            }}
          >
            Back
          </button>
        ) : null}
        {writable && (
          <button
            disabled={pending}
            class={mode === 'delete' ? 'danger' : 'primary'}
            onClick={review ? apply : check}
          >
            {mode === 'delete' ? <Trash2 /> : <Save />}
            {pending ? 'Working…' : review ? 'Confirm ' + mode : 'Review ' + mode}
          </button>
        )}
      </div>
    </Dialog>
  )
}
function Rows({ table }: { table: Table }) {
  const { client, filter, status, go } = usePeer()
  const [criteria, setCriteria] = useState(filter)
  const [draft, edit] = useState(JSON.stringify(filter))
  const [result, set] = useState<Scan<Row>>()
  const [selected, select] = useState<number>()
  const [error, fail] = useState('')
  const [reload, refresh] = useState(0)
  const [limit, cap] = useState(50)
  useEffect(() => {
    const stop = new AbortController()
    set(undefined)
    fail('')
    client
      .scan(table.name, criteria, limit, stop.signal)
      .then((v) => {
        if (!stop.signal.aborted) set(v)
      })
      .catch((e) => {
        if (!stop.signal.aborted) fail(problem(e))
      })
    return () => stop.abort()
  }, [client, table.name, criteria, limit, reload])
  const fields = table.columns.map((c) => c.name)
  return (
    <>
      <div class="bar row-actions">
        <form
          class="filter"
          onSubmit={(e) => {
            e.preventDefault()
            try {
              setCriteria(parseObject(draft))
            } catch (e) {
              fail(problem(e))
            }
          }}
        >
          <label class="grow">
            Equality filter
            <input
              class="mono"
              aria-label="Equality filter"
              type="text"
              value={draft}
              onInput={(e) => edit(e.currentTarget.value)}
              spellcheck={false}
            />
          </label>
          <label>
            Limit
            <select value={limit} onChange={(e) => cap(Number(e.currentTarget.value))}>
              {[25, 50, 100, 500].map((n) => (
                <option value={n}>{n}</option>
              ))}
            </select>
          </label>
          <button class="secondary">
            <Filter />
            Apply
          </button>
          <button
            class="icon"
            type="button"
            aria-label="Clear filter"
            title="Clear filter"
            onClick={() => {
              edit('{}')
              setCriteria({})
            }}
          >
            <X />
          </button>
        </form>
        <div class="actions">
          <button class="subtle" onClick={() => refresh(reload + 1)}>
            <RefreshCw />
            Reload
          </button>
          {status.role !== 'reader' && (
            <button class="primary" onClick={() => select(-1)}>
              <Plus />
              Insert row
            </button>
          )}
        </div>
      </div>
      <ErrorBox text={error} />
      {result ? (
        <article class="panel">
          <div class="bar">
            <h2>
              {table.name}{' '}
              <span class="muted">
                · {number(result.rows.length)}
                {result.truncated ? '+' : ''} rows
              </span>
            </h2>
            <button class="link" onClick={() => go('changes')}>
              <Radio />
              Watch changes
            </button>
          </div>
          <Grid
            fields={fields}
            rows={result.rows.map((r) => fields.map((k) => r[k]))}
            action={(n) => (
              <button class="link" onClick={() => select(n)}>
                <Eye />
                View row
              </button>
            )}
          />
          {result.truncated && (
            <p>More results are available. Narrow the filter, raise the limit or use the SQL editor.</p>
          )}
        </article>
      ) : !error ? (
        <p class="hint">Reading from the local peer…</p>
      ) : null}
      <details class="panel">
        <summary>
          Schema and primary key <ChevronDown />
        </summary>
        <Grid
          fields={['Column', 'Type', 'Key', 'Nullable', 'Default']}
          rows={table.columns.map((c) => [
            c.name,
            c.type,
            table.primary_key.includes(c.name) ? 'Primary' : '—',
            c.nullable ? 'Yes' : 'No',
            c.default,
          ])}
        />
      </details>
      {selected !== undefined && (
        <RowEditor
          table={table}
          row={result?.rows[selected]}
          revisions={result?.revisions ?? {}}
          close={() => select(undefined)}
          changed={() => refresh(reload + 1)}
        />
      )}
    </>
  )
}
export function Browse() {
  const { table, status } = usePeer()
  return (
    <>
      <Heading title="Tables" description={'Only rows visible at ' + status.node.name + ' are returned.'}>
        <Tables />
      </Heading>
      {table ? <Rows key={table.name} table={table} /> : <p>No tables available.</p>}
    </>
  )
}
export function Sql() {
  const { client, table, tables, select, status, refresh } = usePeer()
  const example = (name?: string) => (name ? 'SELECT * FROM ' + name + ' LIMIT 50;' : 'SELECT 1;')
  const [sql, edit] = useState(example(table?.name))
  const [params, bind] = useState('[]')
  const [result, set] = useState<SqlResult>()
  const [error, fail] = useState('')
  const [duration, took] = useState(0)
  const [running, wait] = useState(false)
  const [history, remember] = useState<string[]>([])
  const [statement, shown] = useState('')
  const [review, confirm] = useState(false)
  const run = async () => {
    if (running || !sql.trim()) return
    if (!review && !/^\s*(select|show|table|values|explain)\b/i.test(sql)) {
      confirm(true)
      return
    }
    confirm(false)
    fail('')
    set(undefined)
    wait(true)
    try {
      const args = JSON.parse(params)
      if (!Array.isArray(args)) throw new Error('Bind parameters must be a JSON array.')
      const start = performance.now()
      const output = await client.sql(sql, args)
      took(performance.now() - start)
      set(output)
      shown(sql)
      remember((old) => [sql, ...old.filter((s) => s !== sql)].slice(0, 8))
      refresh()
    } catch (e) {
      fail(problem(e))
    } finally {
      wait(false)
    }
  }
  return (
    <>
      <Heading
        title="SQL editor"
        description={
          'One statement at a time · ' +
          status.node.name +
          ' · ' +
          (status.role === 'reader' ? 'read only' : 'auto-commit')
        }
      />
      <section class="workspace">
        <article class="panel query">
          <div class="bar">
            <h2>Statement</h2>
            <CopyButton text={sql} title="Copy SQL" />
          </div>
          <textarea
            class="editor"
            aria-label="SQL statement"
            rows={7}
            value={sql}
            spellcheck={false}
            onInput={(e) => edit(e.currentTarget.value)}
            onKeyDown={(e) => {
              if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
                e.preventDefault()
                void run()
              }
            }}
          />
          <details>
            <summary>
              Bind parameters <ChevronDown />
            </summary>
            <label>
              JSON array for $1, $2, …
              <input class="mono" value={params} onInput={(e) => bind(e.currentTarget.value)} />
            </label>
          </details>
          <div class="bar">
            <span class="hint">Ctrl / ⌘ + Enter to run</span>
            <button class="primary" disabled={running || !sql.trim()} onClick={run}>
              <Play />
              {running ? 'Running…' : 'Run SQL'}
            </button>
          </div>
        </article>
        <aside class="panel snippets">
          <h2>Tables</h2>
          {tables.map((t) => (
            <button
              class="subtle"
              onClick={() => {
                select(t.name)
                edit(example(t.name))
                bind('[]')
              }}
            >
              <Database />
              {t.name}
            </button>
          ))}
          {history.length > 0 && (
            <>
              <h3>Recent in this tab</h3>
              {history.map((s) => (
                <button
                  class="subtle snippet"
                  onClick={() => {
                    edit(s)
                    bind('[]')
                  }}
                >
                  {s.slice(0, 70)}
                </button>
              ))}
            </>
          )}
        </aside>
      </section>
      <ErrorBox text={error} />
      {result && (
        <article class="panel">
          <div class="bar">
            <h2 class="state yes">
              <CheckCircle2 />
              {result.tag}
            </h2>
            <span class="hint">{number(duration)} ms</span>
          </div>
          {statement !== sql && <p class="hint">Showing the last completed statement.</p>}
          {result.columns.length > 0 && (
            <Grid fields={result.columns.map((f) => f.name)} rows={result.rows.slice(0, 500)} />
          )}
          {result.rows.length > 500 && (
            <p class="hint">Showing 500 of {number(result.rows.length)} returned rows.</p>
          )}
        </article>
      )}
      {review && (
        <Dialog title="Run this statement?" close={() => confirm(false)}>
          <p>Review the SQL before committing it on {status.node.name}.</p>
          <pre tabIndex={0}>{sql}</pre>
          <div class="actions">
            <button class="subtle" onClick={() => confirm(false)}>
              Cancel
            </button>
            <button class="primary" onClick={run}>
              Run and commit
            </button>
          </div>
        </Dialog>
      )}
    </>
  )
}
function Feed({ table }: { table: Table }) {
  const { client } = usePeer()
  const [field, choose] = useState('')
  const [value, edit] = useState('')
  const [events, push] = useState<Change[]>([])
  const [state, show] = useState('Paused')
  const [error, fail] = useState('')
  const [cursor, save] = useState<string>()
  const [count, increment] = useState(0)
  const signal = useRef<AbortController>()
  const running = state === 'Live' || state === 'Connecting'
  const reset = () => {
    save(undefined)
    push([])
    increment(0)
    show('Paused')
    fail('')
  }
  const stop = () => {
    signal.current?.abort()
    show('Paused')
  }
  useEffect(() => () => signal.current?.abort(), [])
  const start = async (fresh: boolean) => {
    signal.current?.abort()
    const controller = new AbortController()
    signal.current = controller
    const saved = fresh ? undefined : cursor
    if (!saved) {
      save(undefined)
      push([])
      increment(0)
    }
    show('Connecting')
    fail('')
    try {
      for await (const event of client.changes(table.name, {
        cursor: saved,
        filter: field ? { [field]: value } : undefined,
        snapshot: !saved,
        signal: controller.signal,
      })) {
        if (controller.signal.aborted) return
        if (event.kind === 'reset') {
          show('Reset required')
          save(undefined)
          fail('This subscriber fell behind. Start a fresh snapshot.')
          return
        }
        if (event.kind === 'ready') {
          show('Live')
          save(event.cursor)
          continue
        }
        if (event.kind === 'change') save(event.cursor)
        increment((n) => n + 1)
        push((old) => [event, ...old].slice(0, 50))
      }
    } catch (e) {
      if (controller.signal.aborted) return
      show('Disconnected')
      fail(problem(e))
    }
  }
  return (
    <>
      <article class="panel feed-toolbar">
        <div class="filter">
          <label>
            Watch
            <select
              aria-label="Subscription key"
              disabled={running}
              value={field}
              onChange={(e) => {
                choose(e.currentTarget.value)
                edit('')
                reset()
              }}
            >
              <option value="">All visible rows</option>
              {table.primary_key.map((key) => (
                <option key={key} value={key}>
                  {key}
                </option>
              ))}
            </select>
          </label>
          {field && (
            <label class="grow">
              Equals
              <input
                aria-label="Subscription value"
                disabled={running}
                autoComplete="off"
                spellcheck={false}
                value={value}
                onInput={(e) => {
                  edit(e.currentTarget.value)
                  reset()
                }}
              />
            </label>
          )}
        </div>
        <div class="bar">
          <strong class={'state ' + (state === 'Live' ? 'yes' : '')}>
            <Radio />
            {state}
          </strong>
          <div class="actions">
            {!running && cursor && (
              <button class="secondary" onClick={() => start(true)}>
                New snapshot
              </button>
            )}
            <button
              class="primary"
              disabled={field !== '' && !value}
              onClick={() => (running ? stop() : start(false))}
            >
              {running ? <Pause /> : <Play />}
              {running ? 'Pause' : cursor ? 'Resume' : 'Start stream'}
            </button>
          </div>
        </div>
        {cursor && (
          <div class="bar cursor">
            <code>{cursor}</code>
            <CopyButton title="Copy cursor" text={cursor} />
          </div>
        )}
      </article>
      <ErrorBox text={error} />
      <article class="panel">
        <div class="bar">
          <h2>Events</h2>
          <span class="hint">{number(count)} received · newest 50</span>
        </div>
        {events.length ? (
          events.map((e, i) => (
            <details key={count - i}>
              <summary>
                <span class="badge">{e.kind}</span> {e.table}{' '}
                {e.kind === 'change'
                  ? '· revision ' + e.index
                  : e.kind === 'snapshot'
                    ? '· ' + e.rows.length + ' rows'
                    : ''}{' '}
                <ChevronDown />
              </summary>
              <pre tabIndex={0}>{pretty(e)}</pre>
            </details>
          ))
        ) : (
          <p class="empty">
            {running
              ? 'Listening for the next committed change.'
              : 'Start a stream to load the current rows and watch new writes.'}
          </p>
        )}
      </article>
    </>
  )
}
export function Changes() {
  const { table } = usePeer()
  return (
    <>
      <Heading
        title="Changes"
        description="Pause and resume from the last received cursor. A fresh snapshot replaces this list."
      >
        <Tables />
      </Heading>
      {table && <Feed key={table.name} table={table} />}
    </>
  )
}
