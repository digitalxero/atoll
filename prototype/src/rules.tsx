import { useState } from 'preact/hooks'
import {
  ArrowUpRight,
  ChevronRight,
  CircleCheck,
  CircleMinus,
  CirclePause,
  CircleSlash2,
  Pencil,
  Plus,
  ShieldCheck,
  Trash2,
} from 'lucide-preact'
import {
  type Customer,
  type Rule,
  customerIds,
  customers,
  labelRule,
  coverageError,
  withRule,
} from './model.ts'
import { access } from './locations'
import { Cloud, Notice, Status, useLinks, useStudio } from './ui'
import { PageHeading } from './navigation'

export function AddRuleButton({ forId }: { forId?: Customer }) {
  const { open } = useStudio()
  return (
    <button class="btn primary" onClick={() => open({ kind: 'rule', customer: forId })}>
      <Plus />
      New rule
    </button>
  )
}

export function CustomerInspector() {
  const { demo, customer, open, setSql, setClient } = useStudio()
  const { admin } = useLinks()
  const explicit = demo.rules.find((r) => r.field === 'customer_id' && r.value === customer)
  const subset = demo.orders.filter((r) => r.customer_id === customer)
  const affected = demo.rules.filter(
    (r) => r.enabled && r.field === 'market' && subset.some((o) => o.market === r.value),
  )
  const permitted = demo.peers.filter((p) => access(demo, p, customer).n > 0)
  const desc = explicit?.enabled ? 'Exclude ' + explicit.excluded.join(', ') : 'No customer exclusion'
  const test = () => {
    setClient(
      demo.peers.find((p) => !p.paused && access(demo, p, customer).n < subset.length)?.id ||
        permitted[0]?.id ||
        demo.peers[0].id,
    )
    setSql("SELECT * FROM orders\nWHERE customer_id = '" + customer + "';")
    admin('sql')
  }
  return (
    <aside class="panel inspector">
      <header class="panel-top">
        <h2>Inspector</h2>
        <ShieldCheck />
      </header>
      <section>
        <h3>{customers[customer]}</h3>
        <code>customer_id = '{customer}'</code>
        <p>
          {subset.length} orders across {permitted.length} active{' '}
          {permitted.length === 1 ? 'peer' : 'peers'}
        </p>
        <div class="inspector-summary">
          <div>Customer rule</div>
          <strong>{desc}</strong>
          {affected.map((r) => (
            <p key={r.id}>
              Also excludes {r.excluded.join(', ')} for {r.value} orders.
            </p>
          ))}
        </div>
        <div class="access-list">
          {demo.peers.map((p) => {
            const result = access(demo, p, customer)
            return (
              <button class="bare" key={p.id} onClick={() => open({ kind: 'peer', id: p.id })}>
                <Cloud name={p.provider} />
                <span>{p.city}</span>
                <b class={result.label.toLowerCase()}>
                  {result.label === 'Allowed' || result.label === 'Partial'
                    ? result.n + ' of ' + subset.length + ' rows'
                    : result.label}
                </b>
                <ChevronRight size={14} />
              </button>
            )
          })}
        </div>
        {explicit ? (
          <button class="btn primary" onClick={() => open({ kind: 'rule', id: explicit.id })}>
            <Pencil size={16} />
            Edit rule
          </button>
        ) : (
          <AddRuleButton forId={customer} />
        )}
        <button class="link" onClick={test}>
          Test client access <ArrowUpRight size={15} />
        </button>
      </section>
    </aside>
  )
}

const statusIcons = {
  Allowed: CircleCheck,
  Partial: CircleMinus,
  Paused: CirclePause,
  Excluded: CircleSlash2,
}
export function Matrix() {
  const { demo, customer, setCustomer } = useStudio()
  return (
    <section class="panel matrix">
      <header class="panel-top">
        <h2>Customer access</h2>
        <span class="table-tag">orders</span>
      </header>
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th>Customer</th>
              {demo.peers.map((p) => (
                <th key={p.id}>
                  <span class="matrix-place">
                    <Cloud name={p.provider} />
                    {p.city}
                  </span>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {customerIds.map((id) => (
              <tr
                key={id}
                class={'click-row ' + (customer === id ? 'selected' : '')}
                onClick={() => setCustomer(id)}
              >
                <th>
                  <button
                    class="bare"
                    aria-label={'Inspect ' + customers[id] + ' ' + id}
                    aria-pressed={customer === id}
                  >
                    {customers[id]} <small>{id}</small>
                  </button>
                </th>
                {demo.peers.map((p) => {
                  const { label, allowed } = access(demo, p, id)
                  const Icon = statusIcons[label]
                  return (
                    <td key={p.id}>
                      <span
                        class={'decision ' + label.toLowerCase()}
                        title={label === 'Partial' ? 'Permits ' + allowed.join(', ') : label}
                      >
                        <Icon size={16} />
                        {label}
                      </span>
                    </td>
                  )
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <p class="matrix-hint">
        Select a customer to inspect access. Partial access depends on the order’s market.
      </p>
    </section>
  )
}

export function RuleList({ compact = false }: { compact?: boolean }) {
  const { demo, open, commit } = useStudio()
  const [error, showError] = useState('')
  function toggle(rule: Rule) {
    const next = withRule(demo, { ...rule, enabled: !rule.enabled })
    const fail = coverageError(next)
    showError(fail)
    if (!fail)
      commit(
        next,
        'Placement',
        rule.enabled ? 'Residency rule disabled' : 'Residency rule enabled',
        labelRule(rule),
      )
  }
  return (
    <section class={'panel rule-list ' + (compact ? 'compact' : '')}>
      <header class="panel-top">
        <h2>Residency rules</h2>
        <span class="table-tag">orders</span>
      </header>
      {!demo.rules.length ? (
        <div class="empty">No exclusions. Add a rule to limit where orders can go.</div>
      ) : (
        demo.rules.map((r) => (
          <article class="rule-row" key={r.id}>
            <div class="rule-info">
              <code>{labelRule(r)}</code>
              <span>Exclude {r.excluded.join(', ')} from replication and client access</span>
            </div>
            {compact ? (
              <Status on={r.enabled}>{r.enabled ? 'Enabled' : 'Disabled'}</Status>
            ) : (
              <button
                class="bare switch-label"
                role="switch"
                aria-checked={r.enabled}
                aria-label={'Enable ' + labelRule(r)}
                onClick={() => toggle(r)}
              >
                <span class="switch" />
                {r.enabled ? 'Enabled' : 'Disabled'}
              </button>
            )}
            <div class="actions">
              <button
                class="btn compact"
                aria-label={'Edit rule ' + labelRule(r)}
                onClick={() => open({ kind: 'rule', id: r.id })}
              >
                <Pencil size={15} />
                Edit
              </button>
              {!compact && (
                <button
                  class="bare icon delete-rule"
                  aria-label={'Delete rule ' + labelRule(r)}
                  title="Delete rule"
                  onClick={() => open({ kind: 'remove', id: r.id })}
                >
                  <Trash2 size={17} />
                </button>
              )}
            </div>
          </article>
        ))
      )}
      {error && <Notice warn>{error}</Notice>}
    </section>
  )
}
export function Rules() {
  return (
    <>
      <PageHeading
        title="Residency"
        detail="A matching order stays off excluded peers. Their clients cannot read or subscribe to it."
      >
        <AddRuleButton />
      </PageHeading>
      <RuleList />
      <div class="policy-layout">
        <Matrix />
        <CustomerInspector />
      </div>
    </>
  )
}
