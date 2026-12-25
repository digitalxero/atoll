import { render } from 'preact'
import { useState, useEffect, useRef, useCallback } from 'preact/hooks'
import {
  Activity,
  ArchiveRestore,
  ArrowRight,
  CheckCircle2,
  ChevronDown,
  CloudOff,
  Database,
  Globe2,
  Home,
  KeyRound,
  LogOut,
  MapPin,
  Menu,
  Radio,
  RefreshCw,
  ShieldCheck,
  SquareTerminal,
  X,
} from 'lucide-preact'
import {
  AtollError,
  Client,
  Console,
  ErrorBox,
  Logo,
  problem,
  type Table,
  type Status,
  type Sample,
  type Page,
  type Row,
  provider,
} from './common'
import { Overview, Placement, Peers } from './overview'
import { Browse, Sql, Changes } from './data'
import { Telemetry, Recovery } from './operations'
import { Postcard } from './Postcard'

const links = {
  home: ['Home', Home],
  peers: ['Peers', MapPin],
  residency: ['Residency', ShieldCheck],
  tables: ['Tables', Database],
  sql: ['SQL editor', SquareTerminal],
  changes: ['Changes', Radio],
  telemetry: ['Telemetry', Activity],
  recovery: ['Recovery', ArchiveRestore],
} as const
const pages = Object.keys(links) as Page[]
function current(): Page {
  const id = location.hash.replace(/^#\/?/, '')
  return pages.find((p) => p === id) || 'home'
}
const content = {
  home: Overview,
  peers: Peers,
  residency: Placement,
  tables: Browse,
  sql: Sql,
  changes: Changes,
  telemetry: Telemetry,
  recovery: Recovery,
}

type Connection = { client: Client; status: Status }
function Login({ connected }: { connected: (conn: Connection) => void }) {
  const [error, fail] = useState('')
  const [busy, loading] = useState(false)
  const field = useRef<HTMLInputElement>(null)
  return (
    <main class="signin">
      <section class="signin-card">
        <div class="bar">
          <Logo />
          <span class="badge yellow">Peer console</span>
        </div>
        <Postcard
          peer={{
            id: 0,
            name: 'local',
            host: 'localhost',
            provider: 'private',
            region: 'local',
            api: 0,
            raft: 0,
            pg: 0,
            client_networks: [],
          }}
          index={0}
        />
        <form
          onSubmit={async (e) => {
            e.preventDefault()
            if (busy) return
            loading(true)
            fail('')
            try {
              const client = new Client(location.origin, field.current!.value.trim())
              const status = await client.status(AbortSignal.timeout(10000))
              field.current!.value = ''
              connected({ client, status })
            } catch (e) {
              fail(problem(e))
              field.current?.select()
            } finally {
              loading(false)
            }
          }}
        >
          <h1>Connect to this peer</h1>
          <p class="origin">
            <Globe2 />
            {location.host}
          </p>
          <label>
            Peer token
            <input
              name="peer-token"
              ref={field}
              type="password"
              placeholder="Enter your 64-character token"
              autoComplete="off"
              spellcheck={false}
              required
            />
          </label>
          <p class="hint">
            Use a reader, writer or admin token from this peer’s <code>client.toml</code>. Your token stays
            in memory until you sign out or reload.
          </p>
          <ErrorBox text={error} />
          <button type="submit" class="primary large" disabled={busy}>
            <KeyRound />
            {busy ? 'Connecting…' : 'Connect'}
            <ArrowRight />
          </button>
        </form>
      </section>
    </main>
  )
}
function Shell({ initial, signout }: { initial: Connection; signout: () => void }) {
  const { client } = initial
  const [status, update] = useState(initial.status)
  const [tables, schemas] = useState<Table[]>([])
  const [name, choose] = useState('orders')
  const [filter, setFilter] = useState<Row>({})
  const [history, track] = useState<Sample[]>([])
  const [page, navigate] = useState<Page>(current)
  const [menu, showMenu] = useState(false)
  const [error, fail] = useState('')
  const [schemaError, loadFailed] = useState('')
  const [message, notify] = useState('')
  const [cycle, bump] = useState(0)
  const timeout = useRef(0)
  const refresh = useCallback(() => bump((n) => n + 1), [])
  const toast = useCallback((msg: string) => {
    notify(msg)
    window.clearTimeout(timeout.current)
    timeout.current = window.setTimeout(() => notify(''), 3800)
  }, [])
  const select = useCallback((n: string) => {
    choose(n)
    setFilter({})
  }, [])
  const go = useCallback((p: Page) => {
    location.hash = '/' + p
    showMenu(false)
  }, [])
  const browse = useCallback(
    (n: string, f: Row) => {
      choose(n)
      setFilter(f)
      go('tables')
    },
    [go],
  )
  useEffect(() => {
    const changed = () => {
      navigate(current())
      showMenu(false)
      window.scrollTo(0, 0)
    }
    window.addEventListener('hashchange', changed)
    return () => {
      window.removeEventListener('hashchange', changed)
      window.clearTimeout(timeout.current)
    }
  }, [])
  useEffect(() => {
    let timer = 0
    const stop = new AbortController()
    const poll = async () => {
      try {
        const next = await client.status(AbortSignal.any([stop.signal, AbortSignal.timeout(6000)]))
        if (stop.signal.aborted) return
        if (next.cluster !== initial.status.cluster || next.node.id !== initial.status.node.id) {
          signout()
          return
        }
        update(next)
        fail('')
        track((h) => [...h.slice(-59), { time: Date.now(), data: next.metrics }])
      } catch (e) {
        if (stop.signal.aborted) return
        if (e instanceof AtollError && e.status === 401) {
          signout()
          return
        }
        fail('Connection interrupted. Showing the last sample. ' + problem(e))
      }
      timer = window.setTimeout(poll, 2000)
    }
    poll()
    return () => {
      stop.abort()
      window.clearTimeout(timer)
    }
  }, [cycle, client])
  useEffect(() => {
    const stop = new AbortController()
    client
      .tables(stop.signal)
      .then(({ tables }) => {
        schemas(tables.map((x) => x.schema))
        loadFailed('')
      })
      .catch((e) => {
        if (!stop.signal.aborted) loadFailed('Schema unavailable. ' + problem(e))
      })
    return () => stop.abort()
  }, [client, cycle, page, status.ready])
  useEffect(() => {
    document.title = links[page][0] + ' · ' + status.node.name + ' · Atoll'
  }, [page])
  const table = tables.find((t) => t.name === name) ?? tables[0]
  const Screen = content[page]
  const ready = status.ready && !error
  const node = status.node
  return (
    <Console.Provider
      value={{ client, status, tables, history, table, select, refresh, toast, go, browse, filter }}
    >
      <div class="shell">
        <a
          class="skip"
          href="#main"
          onClick={(e) => {
            e.preventDefault()
            document.getElementById('main')?.focus()
          }}
        >
          Skip navigation
        </a>
        <header class="top">
          <a href="#/home" aria-label="Atoll home">
            <Logo />
          </a>
          <button class="identity" onClick={() => go('peers')} title="Inspect connected peer">
            <span class="peer">{node.name}</span>
            <span class="region">
              {' '}
              / {provider(node.provider)} · {node.region}
            </span>
            <ChevronDown />
          </button>
          <div class="tools">
            <span class={'state ' + (ready ? 'yes' : 'no')}>
              {ready ? <CheckCircle2 /> : <CloudOff />}
              {error ? 'Offline' : ready ? 'Ready' : 'Degraded'}
            </span>
            <span class="badge yellow">{status.role}</span>
            <button type="button" class="icon" title="Refresh" aria-label="Refresh" onClick={refresh}>
              <RefreshCw />
            </button>
            <button
              type="button"
              class="subtle logout"
              onClick={signout}
              title="Sign out"
              aria-label="Sign out"
            >
              <LogOut />
              <span>Sign out</span>
            </button>
            <button
              type="button"
              class="icon menu"
              aria-label="Navigation menu"
              aria-expanded={menu}
              onClick={() => showMenu(!menu)}
            >
              {menu ? <X /> : <Menu />}
            </button>
          </div>
        </header>
        <nav aria-label="Console" class={menu ? 'open' : ''}>
          {pages.map((p) => {
            const [text, Icon] = links[p]
            return (
              <a
                key={p}
                href={'#/' + p}
                aria-current={page === p ? 'page' : undefined}
                onClick={() => showMenu(false)}
              >
                <Icon />
                {text}
              </a>
            )
          })}
        </nav>
        <main id="main" tabIndex={-1}>
          <ErrorBox text={error || schemaError} />
          <Screen key={page} />
        </main>
        <footer>
          <span>
            Atoll {status.version} · {node.name}
          </span>
          <a href="/licenses.txt">Licenses</a>
        </footer>
        {message && (
          <div class="toast" role="status">
            {message}
          </div>
        )}
      </div>
    </Console.Provider>
  )
}
function App() {
  const [connection, set] = useState<Connection>()
  const disconnect = useCallback(() => {
    set(undefined)
    history.replaceState(null, '', location.pathname)
    document.title = 'Atoll · Peer console'
  }, [])
  useEffect(() => {
    const leave = () => disconnect()
    window.addEventListener('pagehide', leave)
    return () => window.removeEventListener('pagehide', leave)
  }, [])
  return connection ? <Shell initial={connection} signout={disconnect} /> : <Login connected={set} />
}
render(<App />, document.getElementById('app')!)
