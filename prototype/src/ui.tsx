import { createContext, type ComponentChildren } from 'preact'
import { useContext, useEffect, useRef, useState } from 'preact/hooks'
import { Check, Copy, X, ChevronDown, CircleCheck, AlertTriangle } from 'lucide-preact'
import {
  assets,
  selectedBrand,
  type Brand,
  type Page,
  type Picks,
  type Route,
  type Surface,
} from './brands'
import { type Customer, type Demo, type Log, type Provider } from './model.ts'

export type ModalState =
  | { kind: 'picks' | 'choose' | 'reset' | 'add' | 'connect' | 'commands' | 'write' | 'snapshot' }
  | { kind: 'peer'; id: string }
  | { kind: 'rule'; id?: number; customer?: Customer }
  | { kind: 'restore'; id: number }
  | { kind: 'remove'; id: number }
export type WriteSource = { peer: string; customer: Customer }
type StudioState = {
  route: Route
  go: (next: Partial<Route>) => void
  picks: Picks
  pick: (s: Surface, b?: Brand) => void
  notes: string
  setNotes: (s: string) => void
  paired: boolean
  setPaired: (v: boolean) => void
  modal: ModalState | null
  open: (s: ModalState | null) => void
  notify: (message: string) => void
  demo: Demo
  commit: (next: Demo, kind: Log['kind'], title: string, detail: string, quiet?: boolean) => void
  reset: () => void
  client: string
  setClient: (id: string) => void
  sql: string
  setSql: (q: string) => void
  writer: WriteSource
  setWriter: (source: WriteSource) => void
  customer: Customer
  setCustomer: (id: Customer) => void
}
export const Studio = createContext<StudioState>(null!)
export const useStudio = () => useContext(Studio)
export const Theme = createContext<Brand>(selectedBrand)
export const useBrand = () => useContext(Theme)
export function useLinks() {
  const { go, paired, picks, route } = useStudio()
  const brand = useBrand()
  return {
    site: (page: Route['page'] = 'home') =>
      go({ brand: paired ? picks.site || brand : brand, surface: 'site', page }),
    admin: (page: Page = 'home') =>
      go({ brand: paired ? picks.console || brand : brand, surface: 'console', page }),
    showBrand: (next: Brand) => go({ brand: next, page: route.page }),
    studio: (surface = route.surface) => go({ brand: 'studio', surface, page: 'home' }),
  }
}

export function Mark({ id, original = false }: { id?: Brand; original?: boolean }) {
  const current = useBrand()
  const name = id ?? current
  const markup =
    original || name === 'reef'
      ? assets.marks[name]
      : assets.marks[name].replace(/fill="#[A-F\d]+"/i, 'fill="currentColor"')
  return <span class="mark" aria-hidden="true" dangerouslySetInnerHTML={{ __html: markup }} />
}
export function Logo({ action }: { action?: () => void }) {
  const brand = useBrand()
  const content = (
    <span class="logo-shape" aria-hidden="true" dangerouslySetInnerHTML={{ __html: assets.logos[brand] }} />
  )
  return action ? (
    <button class="logo bare" aria-label="Atoll home" onClick={action}>
      {content}
    </button>
  ) : (
    <span class="logo" role="img" aria-label="Atoll">
      {content}
    </span>
  )
}
export function Cloud({ name }: { name: Provider }) {
  return (
    <span class={'cloud-icon cloud-' + name} aria-hidden="true">
      {name === 'AWS' ? (
        <svg viewBox="0 0 32 28">
          <text x="1" y="16" class="aws-word">
            aws
          </text>
          <path
            d="M3 20Q16 27 28 19M24 19l5-1-1 5"
            stroke="#F79721"
            stroke-width="2"
            stroke-linecap="round"
            fill="none"
          />
        </svg>
      ) : name === 'GCP' ? (
        <svg viewBox="0 0 32 28">
          <g fill="none" stroke-width="5.8">
            <path stroke="#E74439" d="M7 14A9 9 0 0 1 23 9" />
            <path stroke="#4087F7" d="M21 7l3 5a6 6 0 0 1-1 12h-8" />
            <path stroke="#32A75C" d="M16 24H9a6 6 0 0 1-4-2" />
            <path stroke="#F9BB01" d="M5 22a6 6 0 0 1 7-10" />
          </g>
        </svg>
      ) : name === 'Azure' ? (
        <svg viewBox="0 0 32 28">
          <path fill="#1375B9" d="M10 1H21L12 27H1Z" />
          <path fill="#0C9DEF" d="M10 1H22L31 27H20L10 18H18Z" />
          <path fill="#106ABA" d="M10 18H23L26 27H20Z" />
        </svg>
      ) : (
        <svg viewBox="0 0 32 28" stroke="currentColor" stroke-width="2.2" fill="none">
          <rect x="3" y="3" width="26" height="9" rx="2" />
          <rect x="3" y="16" width="26" height="9" rx="2" />
          <path d="M8 8h3m-3 13h3" />
        </svg>
      )}
    </span>
  )
}
export function Select({
  label,
  value,
  onChange,
  children,
  extra = '',
  disabled = false,
}: {
  label: string
  value: string
  onChange: (v: string) => void
  children: ComponentChildren
  extra?: string
  disabled?: boolean
}) {
  return (
    <span class={'select ' + extra}>
      <select
        disabled={disabled}
        aria-label={label}
        value={value}
        onChange={(e) => onChange(e.currentTarget.value)}
      >
        {children}
      </select>
      <ChevronDown size={16} />
    </span>
  )
}
export function saveText(file: string, content: string, format = 'text/plain') {
  const url = URL.createObjectURL(new Blob([content], { type: format }))
  const node = document.createElement('a')
  node.href = url
  node.download = file
  document.body.appendChild(node)
  node.click()
  node.remove()
  setTimeout(() => URL.revokeObjectURL(url), 3000)
}
export async function copyText(value: string) {
  try {
    await navigator.clipboard.writeText(value)
    return true
  } catch {
    const area = document.createElement('textarea')
    area.value = value
    area.style.cssText = 'position:fixed;left:0;top:0;opacity:0'
    const previous = document.activeElement as HTMLElement | null
    ;(document.querySelector('dialog[open]') || document.body).appendChild(area)
    area.select()
    let done = false
    try {
      done = document.execCommand('copy')
    } catch {
      /* a sandbox may block clipboard access */
    }
    area.remove()
    previous?.focus({ preventScroll: true })
    return done
  }
}
export function CopyButton({
  text,
  label = 'Copy',
  iconOnly = false,
}: {
  text: string
  label?: string
  iconOnly?: boolean
}) {
  const [result, setResult] = useState('')
  const { notify } = useStudio()
  useEffect(() => {
    if (!result) return
    const timer = setTimeout(() => setResult(''), 1900)
    return () => clearTimeout(timer)
  }, [result])
  return (
    <button
      class={'btn quiet copy ' + (iconOnly ? 'icon' : '')}
      aria-label={result || label}
      title={result || label}
      onClick={async () => {
        if (await copyText(text)) setResult('Copied')
        else {
          setResult('Select text to copy')
          notify('Clipboard unavailable. Select the text to copy it.')
        }
      }}
    >
      {result === 'Copied' ? <Check /> : <Copy />}
      {!iconOnly && (result || label)}
    </button>
  )
}
export function Notice({ children, warn = false }: { children: ComponentChildren; warn?: boolean }) {
  return (
    <div class={'notice ' + (warn ? 'warn' : '')} role={warn ? 'alert' : 'status'}>
      {warn ? <AlertTriangle /> : <CircleCheck />}
      <span>{children}</span>
    </div>
  )
}
export function Dialog({
  title,
  children,
  size = '',
  onClose,
}: {
  title: string
  children: ComponentChildren
  size?: string
  onClose?: () => void
}) {
  const { open } = useStudio()
  const dialog = useRef<HTMLDialogElement>(null)
  const close = () => (onClose ? onClose() : open(null))
  useEffect(() => {
    const d = dialog.current!
    d.showModal()
    const old = document.documentElement.style.overflow
    document.documentElement.style.overflow = 'hidden'
    return () => {
      d.close()
      document.documentElement.style.overflow = old
    }
  }, [])
  return (
    <dialog
      ref={dialog}
      class={'dialog ' + size}
      aria-labelledby="modal-title"
      onCancel={(e) => {
        e.preventDefault()
        close()
      }}
      onClick={(e) => {
        if (e.target === dialog.current) {
          const rect = dialog.current!.getBoundingClientRect()
          if (
            e.clientX < rect.left ||
            e.clientX > rect.right ||
            e.clientY < rect.top ||
            e.clientY > rect.bottom
          )
            close()
        }
      }}
    >
      <header class="dialog-head">
        <h2 id="modal-title">{title}</h2>
        <button class="bare icon" onClick={close} aria-label="Close dialog">
          <X />
        </button>
      </header>
      <div class="dialog-main">{children}</div>
    </dialog>
  )
}
export function Status({ on, children }: { on: boolean; children?: ComponentChildren }) {
  return (
    <span class={'status ' + (on ? 'ok' : 'off')}>
      <i />
      {children ?? (on ? 'Active' : 'Paused')}
    </span>
  )
}
export function ButtonGroup<T extends string>({
  label,
  items,
  value,
  change,
}: {
  label: string
  items: readonly T[]
  value: T
  change: (v: T) => void
}) {
  return (
    <div class="button-group" role="group" aria-label={label}>
      {items.map((v) => (
        <button class="bare" key={v} aria-pressed={value === v} onClick={() => change(v)}>
          {v}
        </button>
      ))}
    </div>
  )
}
