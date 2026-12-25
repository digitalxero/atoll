import { type ComponentChildren } from 'preact'
import { useEffect, useRef, useState } from 'preact/hooks'
import {
  ArrowUpRight,
  Brush,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Columns2,
  Download,
  Expand,
  Globe,
  Heart,
  LayoutDashboard,
  LayoutGrid,
  Minimize,
  SwatchBook,
  X,
} from 'lucide-preact'
import { assets, brands, designs, surfaces, views, type Brand, type Surface } from './brands'
import { Dialog, Logo, Mark, Theme, copyText, saveText, useBrand, useLinks, useStudio } from './ui'
import { Site } from './site'
import { Admin } from './admin'

const icons = { site: Globe, console: LayoutDashboard, identity: SwatchBook }
const fullLabels = { site: 'Website', console: 'Admin console', identity: 'Brand kit' }

function Surfaces() {
  const { go, route, picks, paired } = useStudio()
  return (
    <nav class="surface-nav" aria-label="Preview type">
      {views.map((id) => {
        const Icon = icons[id]
        return (
          <button
            key={id}
            type="button"
            class="bare"
            aria-pressed={route.surface === id}
            onClick={() =>
              go({ surface: id, page: 'home', brand: paired ? picks[id] || route.brand : route.brand })
            }
          >
            <Icon size={16} />
            <span>{surfaces[id]}</span>
          </button>
        )
      })}
    </nav>
  )
}
function HeartButton({ id }: { id: Brand }) {
  const { picks, pick, route } = useStudio()
  const chosen = picks[route.surface] === id
  const label =
    (chosen ? 'Remove ' : 'Pick ') + brands[id].name + ' ' + fullLabels[route.surface].toLowerCase()
  return (
    <button
      class="bare pick-heart icon"
      title={label}
      aria-label={label}
      aria-pressed={chosen}
      onClick={() => pick(route.surface, chosen ? undefined : id)}
    >
      <Heart size={18} fill={chosen ? 'currentColor' : 'none'} />
    </button>
  )
}
function PickButton() {
  const { picks, open } = useStudio()
  const n = Object.values(picks).filter(Boolean).length
  return (
    <button
      class="bare my-picks"
      title="Review your picks"
      onClick={() => open({ kind: 'picks' })}
      aria-label={'My picks' + (n ? ' ' + n + ' selected' : '')}
    >
      <Columns2 size={16} />
      <span>My picks</span> {n > 0 && <b>{n}</b>}
    </button>
  )
}
export function Toolbar() {
  const { route, open, paired, setPaired } = useStudio()
  const { studio, showBrand } = useLinks()
  const brand = useBrand()
  const [focus, setFocus] = useState(false)
  const move = (delta: number) => {
    setPaired(false)
    showBrand(designs[(designs.indexOf(brand) + delta + designs.length) % designs.length])
  }
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !document.querySelector('dialog[open]')) setFocus(false)
    }
    document.addEventListener('keydown', key)
    return () => document.removeEventListener('keydown', key)
  }, [])
  if (focus)
    return (
      <button
        class="bare restore-tools"
        title="Show design controls"
        aria-label="Show design controls"
        onClick={() => setFocus(false)}
      >
        <Minimize size={18} /> Studio
      </button>
    )
  if (route.brand === 'studio')
    return (
      <header class="studio-head">
        <div class="studio-id">
          <Mark original />
          Atoll <em>/</em> <span>Design studio</span>
        </div>
        <Surfaces />
        <PickButton />
      </header>
    )
  return (
    <header class="studio-head tour">
      <div class="studio-left">
        <button class="bare icon" onClick={() => studio()} aria-label="All designs" title="All designs">
          <LayoutGrid />
        </button>
        <i />
        <button class="bare icon switch-arrow" onClick={() => move(-1)} aria-label="Previous design">
          <ChevronLeft />
        </button>
        <button
          class="bare choose-design"
          aria-label={(paired ? 'My mix' : brands[brand].name) + ' · Choose design'}
          onClick={() => open({ kind: 'choose' })}
        >
          <span>{paired ? 'My mix' : brands[brand].name}</span>
          <ChevronDown size={14} />
        </button>
        <button class="bare icon switch-arrow" onClick={() => move(1)} aria-label="Next design">
          <ChevronRight />
        </button>
      </div>
      <Surfaces />
      <div class="studio-right">
        <HeartButton id={brand} />
        <PickButton />
        <button
          class="bare icon focus-mode"
          aria-label="Hide design controls"
          title="Hide design controls"
          onClick={() => setFocus(true)}
        >
          <Expand size={17} />
        </button>
      </div>
    </header>
  )
}

function Mini({ children }: { children: ComponentChildren }) {
  const box = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const el = box.current!
    const measure = () => el.style.setProperty('--scale', String(el.getBoundingClientRect().width / 1320))
    measure()
    const watch = new ResizeObserver(measure)
    watch.observe(el)
    return () => watch.disconnect()
  }, [])
  return (
    <div class="mini" ref={box} inert aria-hidden="true">
      <div class="mini-content">{children}</div>
    </div>
  )
}
export function StudioHome() {
  const { route, go } = useStudio()
  const mode = route.surface
  return (
    <main class="gallery">
      <h1 class="sr-only">Atoll design studio</h1>
      <div class="gallery-grid">
        {designs.map((id) => {
          const b = brands[id]
          const open = () => go({ brand: id, page: 'home' })
          const label = 'Explore ' + b.name + ' ' + fullLabels[mode].toLowerCase()
          return (
            <article key={id} class="gallery-item">
              <div class="preview">
                <Mini>
                  <Theme.Provider value={id}>
                    <div class={'design ' + id}>
                      {mode === 'site' ? (
                        <Site preview />
                      ) : mode === 'console' ? (
                        <Admin preview />
                      ) : (
                        <BrandKit preview />
                      )}
                    </div>
                  </Theme.Provider>
                </Mini>
                <button class="bare peek" onClick={open} aria-label={label}>
                  <span>
                    Explore {b.name} <ArrowUpRight size={16} />
                  </span>
                </button>
              </div>
              <div class="preview-caption">
                <button class="bare preview-name" onClick={open}>
                  <strong>{b.name}</strong>
                  <span>{mode === 'identity' ? b.font : b[mode]}</span>
                </button>
                <HeartButton id={id} />
                <button class="bare icon visit" aria-label={'Open ' + b.name} title={label} onClick={open}>
                  <ArrowUpRight />
                </button>
              </div>
            </article>
          )
        })}
      </div>
      <footer class="gallery-foot">
        <span>Use the hearts to pick a website and console. Try them together in My picks.</span>
        <span>Interactive study · Simulated data</span>
      </footer>
    </main>
  )
}
export function ChooseDialog() {
  const { setPaired } = useStudio()
  const { showBrand, studio } = useLinks()
  const brand = useBrand()
  return (
    <Dialog title="Switch design" size="small">
      <div class="choices">
        {designs.map((id) => (
          <button
            class="bare"
            key={id}
            onClick={() => {
              setPaired(false)
              showBrand(id)
            }}
          >
            <Mark id={id} original />
            {brands[id].name}
            <span class="color-line">
              {Object.values(brands[id].colors)
                .slice(0, 4)
                .map((c) => (
                  <i key={c} style={{ background: c }} />
                ))}
            </span>
            {brand === id && <Check size={17} />}
          </button>
        ))}
        <button class="bare" onClick={() => studio()}>
          <LayoutGrid size={22} />
          All designs
        </button>
      </div>
    </Dialog>
  )
}
export function PicksDialog() {
  const { go, notes, setNotes, picks, pick, setPaired } = useStudio()
  const board = views
    .map((v) => fullLabels[v] + ' — ' + (picks[v] ? brands[picks[v]!].name : 'Undecided'))
    .join('\n')
  function preview(s: Surface) {
    const brand = picks[s]
    if (!brand) return
    setPaired(!!(picks.site && picks.console))
    go({ brand, surface: s, page: 'home' })
  }
  return (
    <Dialog title="My picks" size="picks-dialog">
      <p>
        Try a different look for each part of Atoll. Choose both a website and an admin console to follow
        the link between them.
      </p>
      <div class="picks-grid">
        {views.map((v) => (
          <section key={v}>
            <h3>{fullLabels[v]}</h3>
            <div class="pick-list">
              {designs.map((id) => (
                <button
                  key={id}
                  class="bare"
                  aria-pressed={id === picks[v]}
                  aria-label={fullLabels[v] + ' · ' + brands[id].name}
                  onClick={() => pick(v, picks[v] === id ? undefined : id)}
                >
                  <Mark id={id} original />
                  {brands[id].name}
                  {id === picks[v] && <Check size={15} />}
                </button>
              ))}
            </div>
            {picks[v] && (
              <button class="bare preview-pick" onClick={() => preview(v)}>
                Preview <ArrowUpRight size={15} />
              </button>
            )}
          </section>
        ))}
      </div>
      <label class="field">
        Notes
        <textarea
          rows={3}
          maxLength={4000}
          value={notes}
          placeholder="What should we keep or change?"
          onInput={(e) => setNotes(e.currentTarget.value)}
        />
      </label>
      <div class="actions">
        <button
          class="btn"
          onClick={() =>
            saveText('atoll-picks.txt', 'Atoll design picks\n\n' + board + '\n\n' + notes + '\n')
          }
        >
          <Download />
          Save notes
        </button>
        <button
          class="btn primary"
          disabled={!(picks.site && picks.console)}
          onClick={() => preview('site')}
        >
          Try this mix <ArrowUpRight />
        </button>
      </div>
    </Dialog>
  )
}
export function BrandKit({ preview = false }: { preview?: boolean }) {
  const id = useBrand(),
    b = brands[id]
  const { notify, route } = useStudio()
  const { site, admin } = useLinks()
  const [choice, setChoice] = useState(0)

  const lockup = useRef<HTMLDivElement>(null)
  const [swatch, chooseSwatch] = useState('')
  function downloadLogo() {
    const rendered = lockup.current!.querySelector('svg')!
    const svg = rendered.cloneNode(true) as SVGSVGElement
    for (const part of ['symbol', 'word']) {
      const sel = '[data-part=' + part + ']'
      svg.querySelector(sel)!.setAttribute('fill', getComputedStyle(rendered.querySelector(sel)!).fill)
    }
    saveText('atoll-' + id + '-logo.svg', new XMLSerializer().serializeToString(svg), 'image/svg+xml')
  }
  return (
    <main class="kit">
      <section class="kit-art">
        <div class="kit-lockup" ref={lockup}>
          <div class={'specimen color-' + choice}>
            <Logo />
          </div>
          <div class="kit-swatch">
            {Object.entries(b.colors).map(([name, hex]) => (
              <button
                class="bare"
                key={hex}
                style={{ background: hex }}
                onClick={async () => {
                  chooseSwatch(name + ' · ' + hex)
                  notify((await copyText(hex)) ? hex + ' copied' : 'Selected ' + hex)
                }}
                aria-label={'Copy ' + name + ' ' + hex}
                title={'Copy ' + hex}
              >
                <span>
                  {name}
                  <small>{hex}</small>
                </span>
              </button>
            ))}
          </div>
        </div>
        {!preview && (
          <div class="kit-extras">
            <span aria-live="polite">{swatch || 'Select a swatch to copy its hex value.'}</span>
            <button
              class="link"
              onClick={() =>
                saveText(
                  'atoll-' + id + '-colors.json',
                  JSON.stringify(b.colors, null, 2),
                  'application/json',
                )
              }
            >
              <Download size={15} />
              Save palette
            </button>
          </div>
        )}
      </section>
      <section class="kit-copy">
        <div class="kit-title">
          <Mark original />
          <h1>{route.inStudio ? b.name : 'Atoll brand kit'}</h1>
        </div>
        <p>{b.idea}</p>
        <h2>{b.phrase}</h2>
        <p class="type-note">
          <Brush size={19} />
          {b.font}
          {id === 'signal' || id === 'reef' ? ' + IBM Plex Mono' : id === 'meridian' ? ' + DM Sans' : ''}
        </p>
        {!preview && (
          <>
            <div class="actions">
              <button class="btn" onClick={() => setChoice((choice + 1) % 3)}>
                <SwatchBook />
                Cycle background
              </button>
              <button
                class="btn"
                onClick={() => saveText('atoll-' + id + '.svg', assets.marks[id], 'image/svg+xml')}
              >
                <Download />
                Download mark
              </button>
              <button class="btn primary" onClick={downloadLogo}>
                <Download />
                Download logo
              </button>
            </div>
            <div class="kit-links">
              <button class="link" onClick={() => site()}>
                Website <ArrowUpRight />
              </button>
              <button class="link" onClick={() => admin()}>
                Admin console <ArrowUpRight />
              </button>
            </div>
          </>
        )}
      </section>
    </main>
  )
}
export function Toast({ message, hide }: { message: string; hide: () => void }) {
  return (
    <div role="status" class={'toast ' + (message ? 'visible' : '')}>
      {message}
      <button
        tabIndex={message ? 0 : -1}
        aria-label="Dismiss notification"
        class="bare icon"
        onClick={hide}
      >
        <X size={16} />
      </button>
    </div>
  )
}
