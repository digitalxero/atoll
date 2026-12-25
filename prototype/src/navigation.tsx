import { catalog } from './model.ts'
import {
  Activity,
  ArchiveRestore,
  ArrowLeft,
  ArrowUpRight,
  ChevronRight,
  Database,
  FileClock,
  Globe2,
  LayoutDashboard,
  MapPin,
  Menu,
  Plus,
  Radio,
  RotateCcw,
  Search,
  ShieldCheck,
  SquareTerminal,
  Unplug,
  X,
} from 'lucide-preact'
import { useState } from 'preact/hooks'
import type { ComponentChildren } from 'preact'
import { type Page, pages } from './brands'
import { Logo, useBrand, useLinks, useStudio } from './ui'
export const links = {
  home: { label: 'Overview', icon: LayoutDashboard },
  peers: { label: 'Peers', icon: MapPin },
  rules: { label: 'Residency', icon: ShieldCheck },
  sql: { label: 'SQL editor', icon: SquareTerminal },
  stream: { label: 'Changes', icon: Radio },
  telemetry: { label: 'Telemetry', icon: Activity },
  audit: { label: 'Audit log', icon: FileClock },
  recovery: { label: 'Recovery', icon: ArchiveRestore },
}
export const homes = { lagoon: 'Overview', signal: 'Monitor', reef: 'Home', meridian: 'Policy desk' }
export function NavItems({ current, after }: { current: Page; after?: () => void }) {
  const { admin } = useLinks()
  const brand = useBrand()
  return (
    <>
      {pages.map((id) => {
        const { label, icon: Icon } = links[id]
        const title = id === 'home' ? homes[brand] : label
        return (
          <button
            type="button"
            key={id}
            class="bare nav-item"
            title={title}
            aria-label={title}
            aria-current={current === id ? 'page' : undefined}
            onClick={() => {
              after?.()
              admin(id)
            }}
          >
            <Icon />
            <span>{title}</span>
          </button>
        )
      })}
    </>
  )
}
function AdminNav({ current }: { current: Page }) {
  const { open } = useStudio()
  const { site, admin } = useLinks()
  const brand = useBrand()
  return (
    <aside class="admin-nav">
      <Logo action={() => admin()} />
      <div class="nav-cluster">
        <span>
          <Database />
        </span>
        <div>
          coral-prod<small>Simulated cluster</small>
        </div>
      </div>
      <nav class="admin-links" aria-label="Console navigation">
        <NavItems current={current} />
      </nav>
      <div class="nav-tail">
        <button class="bare nav-item" title="Reset demo" onClick={() => open({ kind: 'reset' })}>
          <RotateCcw />
          <span>Reset demo</span>
        </button>
        <button class="bare nav-item" title="Website" onClick={() => site()}>
          {brand === 'lagoon' ? <ArrowLeft /> : <Globe2 />}
          <span>Website</span>
        </button>
      </div>
    </aside>
  )
}
export function ConsoleShell({ children, page }: { children: ComponentChildren; page: Page }) {
  const brand = useBrand()
  const { site, admin } = useLinks()
  const { open } = useStudio()
  const [menu, toggle] = useState(false)
  const rail = brand === 'lagoon' || brand === 'meridian'
  return (
    <div
      class={
        'console ' + (rail ? 'has-rail' : 'has-tabs') + ' ' + (page === 'home' ? 'dashboard' : 'subpage')
      }
    >
      {rail && <AdminNav current={page} />}
      <div class="console-main">
        <header class="console-top">
          <div class="cluster-line">
            <button
              class="bare icon mobile-toggle"
              aria-label={menu ? 'Close console navigation' : 'Open console navigation'}
              aria-expanded={menu}
              onClick={() => toggle(!menu)}
            >
              {menu ? <X /> : <Menu />}
            </button>
            <Logo action={() => admin()} />
            <span class="crumb">
              <Database />
              coral-prod
            </span>
            {rail && (
              <span class="current-crumb">
                <ChevronRight size={15} />
                {page === 'home' ? homes[brand] : links[page].label}
              </span>
            )}
            <span class="demo-tag">Demo</span>
          </div>
          <div class="admin-tools">
            <button
              class="bare search-trigger"
              title="Search console (Ctrl or Command K)"
              onClick={() => open({ kind: 'commands' })}
            >
              <Search size={17} />
              <span>Search</span> <kbd>{/Mac/.test(navigator.platform) ? '⌘' : 'Ctrl'} K</kbd>
            </button>
            {!rail && (
              <button
                class="bare icon reset-button"
                aria-label="Reset demo"
                title="Reset demo"
                onClick={() => open({ kind: 'reset' })}
              >
                <RotateCcw size={17} />
              </button>
            )}
            {!rail && (
              <button
                class="bare icon back-site"
                aria-label="Website"
                title="Website"
                onClick={() => site()}
              >
                <ArrowUpRight />
              </button>
            )}
            <button
              class="btn primary connect"
              aria-label="Connect"
              onClick={() => open({ kind: 'connect' })}
            >
              <Unplug size={16} />
              <span>Connect</span>
            </button>
          </div>
        </header>
        {!rail && (
          <nav class="admin-links admin-tabs" aria-label="Console navigation">
            <NavItems current={page} />
          </nav>
        )}
        {menu && (
          <nav aria-label="Console menu" class="mobile-list">
            <NavItems current={page} after={() => toggle(false)} />
            <button
              class="bare nav-item"
              onClick={() => {
                toggle(false)
                open({ kind: 'reset' })
              }}
            >
              <RotateCcw /> Reset demo
            </button>
            <button class="bare nav-item" onClick={() => site()}>
              <ArrowLeft /> Website
            </button>
          </nav>
        )}
        <main class="console-page">{children}</main>
        <footer class="admin-footer">
          <span>Local sandbox. All connections, metrics and writes are simulated.</span>
          <button class="link" onClick={() => open({ kind: 'reset' })}>
            Reset demo
          </button>
        </footer>
      </div>
    </div>
  )
}
export function PageHeading({
  title,
  detail,
  children,
}: {
  title: string
  detail?: ComponentChildren
  children?: ComponentChildren
}) {
  return (
    <div class="page-heading">
      <div>
        <h1>{title}</h1>
        {detail && <div class="page-detail">{detail}</div>}
      </div>
      {children && <div class="actions">{children}</div>}
    </div>
  )
}
export function AddPeerButton() {
  const { open, demo } = useStudio()
  return (
    <button
      class="btn primary"
      onClick={() => open({ kind: 'add' })}
      disabled={demo.peers.length >= catalog.length}
    >
      <Plus />
      Add peer
    </button>
  )
}
export function WriteButton({ label = 'New order' }: { label?: string }) {
  const { open } = useStudio()
  return (
    <button class="btn primary" onClick={() => open({ kind: 'write' })}>
      <Plus />
      {label}
    </button>
  )
}
