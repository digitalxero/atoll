import { createContext, type ComponentChildren } from 'preact'
import { useContext, useEffect, useRef, useState } from 'preact/hooks'
import { AlertCircle, Check, Copy, X } from 'lucide-preact'
import {
  Client,
  AtollError,
  type Table,
  type Status,
  type Row,
  type Peer,
} from '../../clients/typescript/src/index'

export type { Table, Status, Row, Peer }
export { Client, AtollError }

export interface Sample {
  time: number
  data: Record<string, number>
}
export type Page = 'home' | 'peers' | 'residency' | 'tables' | 'sql' | 'changes' | 'telemetry' | 'recovery'
export type PeerClient = Pick<
  Client,
  | 'status'
  | 'tables'
  | 'sql'
  | 'placement'
  | 'scan'
  | 'write'
  | 'changes'
  | 'backup'
  | 'checksums'
  | 'checkpoint'
  | 'transfer'
>
export interface View {
  client: PeerClient
  status: Status
  tables: Table[]
  history: Sample[]
  table?: Table
  select: (name: string) => void
  refresh: () => void
  toast: (msg: string) => void
  go: (page: Page) => void
  browse: (table: string, filter: Row) => void
  filter: Row
}
export const Console = createContext<View | null>(null)
export function usePeer() {
  return useContext(Console)!
}
export const number = (v: number) => v.toLocaleString('en-US', { maximumFractionDigits: 1 })
export const bytes = (value: number) => {
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB']
  let i = 0
  while (value >= 1024 && i < units.length - 1) {
    value /= 1024
    i++
  }
  return number(value) + ' ' + units[i]
}
export const format = (v: unknown) => (typeof v === 'object' ? JSON.stringify(v) : String(v))
export const pretty = (v: unknown) => JSON.stringify(v, null, 2)
export function problem(e: unknown) {
  if (e instanceof AtollError) return e.code + ' · ' + e.message
  return e instanceof Error ? e.message : String(e)
}
export const label = (name: string) => name[0].toUpperCase() + name.slice(1)
export const provider = (name: string) =>
  ({ aws: 'AWS', azure: 'Azure', gcp: 'Google Cloud', private: 'Private' })[name] || name
export const address = (peer: Peer, port: number) =>
  (peer.host.includes(':') ? '[' + peer.host + ']' : peer.host) + ':' + port
export function Logo() {
  return <img src="./logo.svg" class="logo" width={116} height={41} alt="Atoll" />
}
export function ErrorBox({ text }: { text: string }) {
  return text ? (
    <div class="error" role="alert">
      <AlertCircle size={19} />
      <span>{text}</span>
    </div>
  ) : null
}
export function Heading({
  title,
  description,
  children,
}: {
  title: string
  description?: ComponentChildren
  children?: ComponentChildren
}) {
  return (
    <div class="heading">
      <div>
        <h1>{title}</h1>
        {description && <div class="subhead">{description}</div>}
      </div>
      {children && <div class="actions">{children}</div>}
    </div>
  )
}
export function CopyButton({ text, title = 'Copy' }: { text: string; title?: string }) {
  const [done, set] = useState(false)
  const { toast } = usePeer()
  return (
    <button
      type="button"
      class="subtle"
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(text)
          set(true)
          setTimeout(() => set(false), 1600)
        } catch {
          toast('Clipboard unavailable. Select the text to copy it.')
        }
      }}
    >
      {done ? <Check /> : <Copy />}
      {done ? 'Copied' : title}
    </button>
  )
}
export function Tables() {
  const { tables, table, select } = usePeer()
  return (
    <label class="control">
      Table
      <select aria-label="Table" value={table?.name ?? ''} onChange={(e) => select(e.currentTarget.value)}>
        {tables.map((t) => (
          <option key={t.name} value={t.name}>
            {t.name}
          </option>
        ))}
      </select>
    </label>
  )
}
export function Dialog({
  title,
  children,
  close,
}: {
  title: string
  children: ComponentChildren
  close: () => void
}) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    const dialog = ref.current!
    dialog.showModal()
    return () => dialog.close()
  }, [])
  return (
    <dialog
      ref={ref}
      aria-labelledby="dialog-title"
      onCancel={(e) => {
        e.preventDefault()
        close()
      }}
    >
      <div class="bar">
        <h2 id="dialog-title">{title}</h2>
        <button type="button" class="icon" aria-label="Close dialog" onClick={close}>
          <X />
        </button>
      </div>
      {children}
    </dialog>
  )
}
export function Grid({
  fields,
  rows,
  action,
}: {
  fields: string[]
  rows: unknown[][]
  action?: (n: number) => ComponentChildren
}) {
  return (
    <div class="table-wrap" tabIndex={0} role="region" aria-label="Results">
      <table>
        <thead>
          <tr>
            {fields.map((name, i) => (
              <th key={i} scope="col">
                {name}
              </th>
            ))}
            {action && <th scope="col">Actions</th>}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, i) => (
            <tr key={i}>
              {row.map((v, j) => (
                <td key={j}>{v === null ? <span class="null">NULL</span> : format(v)}</td>
              ))}
              {action && <td>{action(i)}</td>}
            </tr>
          ))}
        </tbody>
      </table>
      {!rows.length && <p class="empty">No rows returned by this peer.</p>}
    </div>
  )
}
export function Spark({ points, title }: { points: number[]; title: string }) {
  const max = Math.max(...points, 1)
  const data = points
    .map((v, i) => [(i + 60 - points.length) * 10, 93 - 84 * (v / max)].join(','))
    .join(' ')
  return (
    <svg class="spark" viewBox="0 0 590 102" preserveAspectRatio="none" role="img" aria-label={title}>
      {[10, 51, 93].map((y) => (
        <path key={y} d={'M0 ' + y + 'H590'} stroke="#d8cfc7" strokeDasharray="4 5" />
      ))}
      {points.length > 1 && (
        <>
          <polygon
            points={[(60 - points.length) * 10 + ',93', data, '590,93'].join(' ')}
            fill="#c9b7ff"
            opacity=".44"
          />
          <polyline
            points={data}
            fill="none"
            stroke="#71499f"
            strokeWidth={3}
            vectorEffect="non-scaling-stroke"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </>
      )}
    </svg>
  )
}
export function rates(history: Sample[], metric: string) {
  return history
    .slice(1)
    .map((s, i) =>
      Math.max(
        0,
        ((s.data[metric] - history[i].data[metric]) * 1000) / Math.max(1, s.time - history[i].time),
      ),
    )
}
