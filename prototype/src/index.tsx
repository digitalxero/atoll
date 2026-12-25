import { render } from 'preact'
import { useEffect, useRef, useState } from 'preact/hooks'
import {
  assets,
  brands,
  designs,
  pages,
  selectedBrand,
  sitePages,
  surfaces,
  views,
  type Brand,
  type Picks,
  type Route,
  type Surface,
} from './brands'
import { initialDemo, defaultSQL, record, type Customer, type Demo, type Log } from './model.ts'
import { Studio, Theme, type ModalState, type WriteSource } from './ui'
import { BrandKit, ChooseDialog, PicksDialog, StudioHome, Toast, Toolbar } from './studio'
import { Site } from './site'
import { Admin } from './admin'
import { AdminDialog } from './dialogs'

const key = 'atoll-studio-favorites-1'
function loadFavorites(): { notes: string; picks: Picks } {
  try {
    const data = JSON.parse(localStorage.getItem(key) || '{}')
    const picks = Object.fromEntries(
      views.filter((k) => designs.includes(data.picks?.[k])).map((k) => [k, data.picks[k]]),
    )
    return { picks, notes: typeof data.notes === 'string' ? data.notes : '' }
  } catch {
    return { picks: {}, notes: '' }
  }
}
function parseRoute(): Route {
  const [first, second, third] = location.hash.replace(/^#\/?/, '').split('/')
  // Preserve bookmarked comparison links. Unprefixed routes always use Atoll's chosen identity.
  const preview = first === 'studio' ? first : designs.find((id) => id === first)
  const surface = preview
    ? views.find((id) => id === second) || 'site'
    : first === 'admin'
      ? 'console'
      : first === 'brand'
        ? 'identity'
        : 'site'
  const requested = preview ? third : surface === 'site' ? first : second
  const valid = surface === 'site' ? sitePages : surface === 'console' ? pages : (['home'] as const)
  const page = valid.find((id) => id === requested) || 'home'
  return { inStudio: !!preview, brand: preview || selectedBrand, surface, page }
}
function url(route: Route) {
  const root = route.inStudio
    ? route.brand + '/' + route.surface
    : { site: '', console: 'admin', identity: 'brand' }[route.surface]
  return '#/' + [root, route.page === 'home' ? '' : route.page].filter(Boolean).join('/')
}
const readSize = () => {
  if (!assets.inline) document.documentElement.style.setProperty('--screen', window.innerHeight + 'px')
}
function App() {
  const [route, setRoute] = useState(parseRoute)
  const [favorites, setFavorites] = useState(() => (route.inStudio ? loadFavorites() : null))
  const [paired, setPaired] = useState(false)
  const [modal, open] = useState<ModalState | null>(null)
  const [demo, setDemo] = useState(() => initialDemo())
  const [client, setClient] = useState('us-west-2')
  const [customer, setCustomer] = useState<Customer>('x')
  const [sql, setSql] = useState(defaultSQL)
  const [writer, setWriter] = useState<WriteSource>({ peer: 'europe-west3', customer: 'tide' })
  const [toast, setToast] = useState('')
  const [revision, setRevision] = useState(0)
  const timer = useRef<number | undefined>(undefined)
  const [localOnly, setLocalOnly] = useState(false)
  function notify(s: string) {
    window.clearTimeout(timer.current)
    setToast(s)
    timer.current = window.setTimeout(() => setToast(''), 3000)
  }
  function commit(next: Demo, kind: Log['kind'], title: string, detail: string, quiet = false) {
    const updated = record(next, kind, title, detail)
    setDemo(updated)
    if (quiet) return
    open(null)
    notify(title)
  }
  function reset() {
    setDemo(initialDemo())
    setRevision((v) => v + 1)
    setClient('us-west-2')
    setCustomer('x')
    setWriter({ peer: 'europe-west3', customer: 'tide' })
    setSql(defaultSQL)
    open(null)
    notify(route.inStudio ? 'Demo reset. Your design picks are unchanged.' : 'Demo reset.')
  }
  function pick(s: Surface, b?: Brand) {
    setFavorites((last) => last && { ...last, picks: { ...last.picks, [s]: b } })
    if (paired && !b && s !== 'identity') setPaired(false)
    if (!modal) notify(b ? brands[b].name + ' picked for ' + surfaces[s].toLowerCase() : 'Pick removed')
  }
  function change(next: Route) {
    if (next.brand === 'studio') setPaired(false)
    setRoute(next)
    open(null)
    setToast('')
    document.querySelector('.scroll-area')?.scrollTo(0, 0)
    window.scrollTo(0, 0)
    requestAnimationFrame(() =>
      document.querySelector<HTMLElement>('.page-focus')?.focus({ preventScroll: true }),
    )
  }
  function go(next: Partial<Route>) {
    const target = { ...route, ...next }
    if (!assets.inline && url(target) !== location.hash) {
      try {
        history.pushState({}, '', url(target))
      } catch {
        location.hash = url(target)
      }
    }
    change(target)
  }
  useEffect(() => {
    function back() {
      setPaired(false)
      change(parseRoute())
    }
    window.addEventListener('popstate', back)
    window.addEventListener('hashchange', back)
    window.addEventListener('resize', readSize)
    return () => {
      window.removeEventListener('popstate', back)
      window.removeEventListener('hashchange', back)
      window.removeEventListener('resize', readSize)
    }
  }, [])
  useEffect(() => {
    if (!route.inStudio) return
    if (!favorites) {
      setFavorites(loadFavorites())
      return
    }
    try {
      localStorage.setItem(key, JSON.stringify(favorites))
    } catch {
      setLocalOnly(true)
    }
  }, [favorites, route.inStudio])
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (
        !modal &&
        route.surface === 'console' &&
        route.brand !== 'studio' &&
        (e.metaKey || e.ctrlKey) &&
        e.key.toLowerCase() === 'k'
      ) {
        e.preventDefault()
        open({ kind: 'commands' })
      }
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [modal, route])
  const inGallery = route.brand === 'studio'
  const brand = route.brand === 'studio' ? selectedBrand : route.brand
  useEffect(() => {
    const icon = document.querySelector<HTMLLinkElement>('link[rel=icon]')
    if (icon) icon.href = 'data:image/svg+xml,' + encodeURIComponent(assets.marks[brand])
    const title = route.inStudio
      ? inGallery
        ? 'Design studio'
        : brands[brand].name + ' · ' + surfaces[route.surface]
      : { site: brands[brand].phrase, console: 'Admin console', identity: 'Brand kit' }[route.surface]
    document.title = 'Atoll · ' + title
  }, [route])
  const neutral = modal && (modal.kind === 'picks' || modal.kind === 'choose')
  return (
    <Studio.Provider
      value={{
        route,
        go,
        picks: favorites?.picks || {},
        pick,
        notes: favorites?.notes || '',
        setNotes: (notes) => setFavorites((v) => v && { ...v, notes }),
        paired,
        setPaired,
        modal,
        open,
        notify,
        demo,
        commit,
        reset,
        client,
        setClient,
        writer,
        setWriter,
        sql,
        setSql,
        customer,
        setCustomer,
      }}
    >
      <Theme.Provider value={brand}>
        <div
          class={
            'workspace ' + (inGallery ? 'show-gallery' : 'in-preview') + (route.inStudio ? '' : ' atoll')
          }
        >
          {route.inStudio && <Toolbar />}
          <div class="scroll-area">
            <div tabIndex={-1} class="page-focus" key={url(route) + '-' + revision}>
              {inGallery ? (
                <StudioHome />
              ) : (
                <div class={'design ' + brand}>
                  {route.surface === 'site' ? (
                    <Site />
                  ) : route.surface === 'identity' ? (
                    <BrandKit />
                  ) : (
                    <Admin />
                  )}
                </div>
              )}
            </div>
            {localOnly && inGallery && (
              <small class="storage-note">
                Storage is unavailable here. Save your notes before closing this preview.
              </small>
            )}
          </div>
          {modal && (
            <div key={modal.kind} class={'overlay ' + (neutral ? 'studio-theme' : brand)}>
              {modal.kind === 'choose' ? (
                <ChooseDialog />
              ) : modal.kind === 'picks' ? (
                <PicksDialog />
              ) : (
                <AdminDialog modal={modal} />
              )}
            </div>
          )}
          <Toast message={toast} hide={() => setToast('')} />
        </div>
      </Theme.Provider>
    </Studio.Provider>
  )
}
readSize()
render(<App />, document.getElementById('app')!)
