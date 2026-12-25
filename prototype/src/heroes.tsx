import { useState } from 'preact/hooks'
import {
  ArrowDown,
  ArrowRight,
  ArrowUpRight,
  Check,
  ChevronLeft,
  ChevronRight,
  CodeXml,
  Menu,
  Play,
  Radio,
  Terminal,
  X,
  Zap,
} from 'lucide-preact'
import { assets, type SitePage } from './brands'
import { catalog } from './model.ts'
import { Logo, useBrand, useLinks, useStudio } from './ui'
import { Orbit } from './orbit'

export const sections: Record<SitePage, string> = {
  home: 'Home',
  architecture: 'How it works',
  clients: 'Developers',
  enterprise: 'Enterprise',
}
export function SiteHeader() {
  const { site, admin } = useLinks()
  const { route } = useStudio()
  const brand = useBrand()
  const [menu, setMenu] = useState(false)
  const close = () => setMenu(false)
  const links = (Object.keys(sections) as SitePage[]).slice(1).map((k) => (
    <button
      key={k}
      class="bare"
      aria-current={route.page === k ? 'page' : undefined}
      onClick={() => {
        close()
        site(k)
      }}
    >
      {k === 'architecture' && brand === 'meridian'
        ? 'Architecture'
        : k === 'clients' && brand === 'signal'
          ? 'Client SDKs'
          : sections[k]}
    </button>
  ))
  return (
    <header class="web-header">
      <Logo
        action={() => {
          close()
          site()
        }}
      />
      <nav aria-label="Website navigation">{links}</nav>
      <div class="web-actions">
        <button class="btn open-console" onClick={() => admin()}>
          {brand === 'signal' && <Terminal />}Open console{brand !== 'signal' && <ArrowUpRight size={16} />}
        </button>
        <button
          class="bare icon mobile-menu"
          aria-label={menu ? 'Close navigation' : 'Open navigation'}
          aria-expanded={menu}
          onClick={() => setMenu(!menu)}
        >
          {menu ? <X /> : <Menu />}
        </button>
      </div>
      {menu && (
        <nav class="website-menu" aria-label="Site pages">
          {links}
        </nav>
      )}
    </header>
  )
}

export function LagoonHero() {
  const { admin, site } = useLinks()
  const [source, setSource] = useState(-1)
  const [pulse, send] = useState(0)
  const peers = catalog.slice(0, 3)
  const trace = (i: number) => {
    setSource(i)
    send((n) => n + 1)
  }
  return (
    <section class="lagoon-hero hero">
      <div class="lagoon-photo">
        <img src={assets.art.lagoon} alt="Three palm-covered islands around a turquoise lagoon" />
        <div class="beacons">
          {source >= 0 && (
            <svg class="routes" aria-hidden="true" viewBox="0 0 1000 500" key={pulse}>
              {[
                [477, 244],
                [709, 73],
                [742, 392],
              ].map(([x, y], i) => {
                const [x0, y0] = [
                  [477, 244],
                  [709, 73],
                  [742, 392],
                ][source]
                return (
                  source !== i && (
                    <path key={i} d={'M' + x0 + ' ' + y0 + ' Q610 230 ' + x + ' ' + y} pathLength="1" />
                  )
                )
              })}
            </svg>
          )}
          {peers.map((p, i) => (
            <button
              key={p.id}
              class={'bare beacon pin-' + i}
              aria-pressed={source === i}
              onClick={() => trace(i)}
              aria-label={'Trace a write from ' + p.provider + ' ' + p.city}
            >
              <i />
              <span>
                {p.provider} <small>{p.city}</small>
              </span>
            </button>
          ))}
        </div>
      </div>
      <SiteHeader />
      <div class="lagoon-copy">
        <h1>
          One database.
          <br />
          Many shores.
        </h1>
        <p>Read and write from any cloud. Keep each customer’s rows in the places they choose.</p>
        <div class="actions">
          <button class="btn primary large" onClick={() => admin()}>
            Explore the console <ArrowUpRight />
          </button>
          <button class="bare trace-link" onClick={() => trace((source + 1) % 3)}>
            <span>
              <Play fill="currentColor" size={14} />
            </span>
            Trace a write
          </button>
        </div>
      </div>
      <div class="lagoon-bottom">
        <button class="bare" onClick={() => site('architecture')}>
          <ArrowDown size={16} />
          How replication works
        </button>
        {source < 0 ? (
          <span>Choose an island to trace a sample write</span>
        ) : (
          <div class="trace-receipt" role="status" key={pulse}>
            <Check size={16} />
            {peers[source].city} wrote order #{4800 + pulse}.{' '}
            {peers
              .filter((_, i) => i !== source)
              .map((p) => p.city)
              .join(' and ')}{' '}
            received it.
            <button class="bare" aria-label="Clear trace" onClick={() => setSource(-1)}>
              <X size={16} />
            </button>
          </div>
        )}
      </div>
    </section>
  )
}

export function SignalHero() {
  const { site } = useLinks()
  const [event, send] = useState(0)
  const id = 4801 + event
  return (
    <section class="signal-hero hero">
      <SiteHeader />
      <div class="signal-copy">
        <h1>Every write goes live.</h1>
        <p>A multi-cloud database that streams committed changes straight to your clients.</p>
        <div class="actions">
          <button class="btn primary large" onClick={() => send((n) => n + 1)}>
            <Zap fill="currentColor" size={17} />
            Send a sample write
          </button>
          <button class="btn large sdk-button" onClick={() => site('clients')}>
            <CodeXml />
            View client code
          </button>
        </div>
      </div>
      <div class="orbit-scene">
        <Orbit event={event} />
        <div class="sample-packet" key={event} aria-live="polite">
          <Radio size={18} />
          <span>
            orders<span class="packet-punc">.</span>insert
          </span>
          <span class="packet-id">#{id}</span>
          <i />
          <span class="packet-delivered">{event > 0 ? 'Delivered' : 'Subscribed'}</span>
        </div>
      </div>
      <div class="signal-caption">
        <span>Simulated feed</span>
        <span>
          Oregon <span>⟶</span> Frankfurt <span>⟶</span> Tokyo
        </span>
      </div>
    </section>
  )
}
export function ReefHero({ tryRule }: { tryRule: () => void }) {
  const { admin } = useLinks()
  return (
    <section class="reef-hero hero">
      <SiteHeader />
      <div class="reef-stage">
        <figure>
          <img
            src={assets.art.reef}
            alt="Three cheerful servers sharing updates between islands linked by bridges"
          />
        </figure>
        <div class="reef-copy">
          <h1>
            A home for
            <br />
            every row.
          </h1>
          <p>
            Meet Atoll, a database that lives in more than one cloud. Choose where your data belongs and
            watch updates reach your apps.
          </p>
          <div class="actions">
            <button class="btn large rule-btn" onClick={tryRule}>
              Try a placement rule <ArrowRight />
            </button>
            <button class="bare reef-admin-link" onClick={() => admin()}>
              Visit the console <ArrowUpRight size={16} />
            </button>
          </div>
        </div>
      </div>
      <svg class="reef-wave" viewBox="0 0 1440 50" preserveAspectRatio="none" aria-hidden="true">
        <path
          d={'M-60 28' + Array.from({ length: 15 }, () => 'q26 22 52 0t52 0').join('') + 'v40H-60Z'}
          fill="#ffdf69"
          stroke="#31213f"
          stroke-width="2.5"
        />
      </svg>
    </section>
  )
}
const principles = [
  [
    'The geography',
    'of data.',
    'Decide where a row can live and who can read it. Keep one table across clouds and private data centers.',
    'Explore residency',
    'architecture',
  ],
  [
    'Every peer',
    'can write.',
    'Send a transaction to any eligible location. Each peer can take writes for the rows it is allowed to hold.',
    'Inspect the cluster',
    'peers',
  ],
  [
    'From commit',
    'to client.',
    'Subscribe to the rows your application needs. Receive permitted changes when a transaction commits.',
    'Read the examples',
    'clients',
  ],
] as const
export function MeridianHero() {
  const { site, admin } = useLinks()
  const [idx, choose] = useState(0)
  const [line, second, copy, action, target] = principles[idx]
  return (
    <section class="meridian-hero hero">
      <SiteHeader />
      <div class="meridian-stage">
        <div class="meridian-copy">
          <div aria-live="polite" key={idx}>
            <h1>
              {line}
              <br />
              {second}
            </h1>
            <p>{copy}</p>
          </div>
          <button
            class="btn primary large"
            onClick={() => (target === 'peers' ? admin(target) : site(target))}
          >
            {action}
            <ArrowRight size={18} />
          </button>
        </div>
        <figure class="model-block">
          <img
            src={assets.art.meridian}
            alt="A stepped circular colonnade split into three stone sections, one lacquered red"
          />
        </figure>
      </div>
      <div class="principles-bar">
        <span>Design principles</span>
        <div>
          {['Residency', 'Active peers', 'Live clients'].map((p, i) => (
            <button key={p} class="bare" aria-pressed={idx === i} onClick={() => choose(i)}>
              {p}
            </button>
          ))}
        </div>
        <div class="principle-arrows">
          <button class="bare icon" aria-label="Previous principle" onClick={() => choose((idx + 2) % 3)}>
            <ChevronLeft />
          </button>
          <span>0{idx + 1} / 03</span>
          <button class="bare icon" aria-label="Next principle" onClick={() => choose((idx + 1) % 3)}>
            <ChevronRight />
          </button>
        </div>
      </div>
    </section>
  )
}
