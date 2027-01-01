// Public GitLab Pages UI. Optional cookieless analytics lives in analytics.ts;
// it is built separately and only included when an account is configured.
const one = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector)
const all = <T extends HTMLElement = HTMLElement>(selector: string) =>
  Array.from(document.querySelectorAll<T>(selector))
const menu = one<HTMLButtonElement>('.menu')
menu?.addEventListener('click', () => {
  const expand = menu.getAttribute('aria-expanded') !== 'true'
  menu.setAttribute('aria-expanded', String(expand))
  one('#links')?.classList.toggle('open', expand)
})
for (const link of all('#links a'))
  link.addEventListener('click', () => {
    if (menu?.getAttribute('aria-expanded') === 'true') menu.click()
  })
document.addEventListener('keydown', (event) => {
  if (event.key === 'Escape' && menu?.getAttribute('aria-expanded') === 'true') {
    menu.click()
    menu.focus()
  }
})
async function copy(button: HTMLButtonElement, text: string) {
  if (button.disabled) return
  button.disabled = true
  const label = button.firstChild!
  const old = label.textContent
  try {
    await navigator.clipboard.writeText(text)
    label.textContent = 'Copied'
  } catch {
    label.textContent = 'Select text to copy'
  }
  window.setTimeout(() => {
    label.textContent = old
    button.disabled = false
  }, 1800)
}
for (const button of all<HTMLButtonElement>('[data-copy]')) {
  const src = one('#' + button.dataset.copy)
  if (src) button.addEventListener('click', () => copy(button, src.textContent ?? ''))
}
for (const pre of all<HTMLPreElement>('.prose pre')) {
  const snippet = pre.querySelector('code')
  if (!snippet) continue
  pre.tabIndex = 0
  const button = document.createElement('button')
  button.className = 'copy-block'
  button.type = 'button'
  button.textContent = 'Copy'
  button.addEventListener('click', () => copy(button, snippet.textContent ?? ''))
  const container = document.createElement('div')
  container.className = 'block'
  pre.replaceWith(container)
  container.append(button, pre)
}
const tabs = all<HTMLButtonElement>('[data-language]')
for (const tab of tabs) {
  tab.addEventListener('click', () => {
    for (const other of tabs) other.setAttribute('aria-pressed', String(tab === other))
    const example = one('#example-' + tab.dataset.language)!
    one('#snippet')!.textContent = example.textContent
    const link = one<HTMLAnchorElement>('#library')!
    link.href = link.href.replace(/clients\/[^/]*$/, 'clients/' + tab.dataset.language)
    link.firstChild!.textContent = tab.innerText + ' setup '
  })
}

const excluded = one<HTMLSelectElement>('#exclude')
if (excluded) {
  let customer = 'x'
  const controls = all<HTMLButtonElement>('[data-customer]')
  const cards = all('.island')
  const rule = one('#rule')!
  const result = one<HTMLDialogElement>('#result')!
  const names: Record<string, string> = { aws: 'AWS', gcp: 'Google Cloud', azure: 'Azure' }
  const orders: Record<string, string[][]> = {
    x: [
      ['1031', 'Helsinki', 'Packed'],
      ['1032', 'Berlin', 'Shipped'],
      ['1033', 'Osaka', 'Delivered'],
    ],
    coral: [
      ['1034', 'Portland', 'Shipped'],
      ['1036', 'Vancouver', 'Received'],
    ],
  }
  const blocked = (card: HTMLElement) => customer === 'x' && excluded.value === card.dataset.provider
  const update = () => {
    const provider = excluded.value
    for (const button of controls)
      button.setAttribute('aria-pressed', String(button.dataset.customer === customer))
    for (const card of cards) {
      const off = blocked(card)
      card.classList.toggle('off', off)
      card.querySelector('.state')!.textContent = off ? 'No access' : orders[customer].length + ' orders'
      card.querySelector('.access')!.textContent = off
        ? 'No storage, reads or writes'
        : 'Can store, read and write'
    }
    one('#verdict')!.textContent =
      provider === 'none' || customer !== 'x'
        ? 'All three peers can serve these orders. Any two can confirm a write.'
        : names[provider] + ' is excluded. Both remaining peers must confirm a write.'
    one('#toml')!.textContent =
      provider === 'none'
        ? '# No exclusion. Every peer is eligible.'
        : '[[tables.exclude]]\nfield = "customer_id"\nequals = "x"\nproviders = ["' + provider + '"]'
  }
  for (const button of controls)
    button.addEventListener('click', () => {
      customer = button.dataset.customer!
      update()
    })
  excluded.addEventListener('change', update)
  one('#rule-toggle')!.addEventListener('click', (e) => {
    rule.hidden = !rule.hidden
    const button = e.currentTarget as HTMLButtonElement
    button.setAttribute('aria-expanded', String(!rule.hidden))
    button.firstChild!.textContent = rule.hidden ? 'Show configuration ' : 'Hide configuration '
  })
  for (const card of cards)
    card.querySelector('button')!.addEventListener('click', () => {
      one('#result-title')!.textContent = 'Reading from ' + card.dataset.city
      one('#query')!.textContent =
        "SELECT id, market, status FROM orders\nWHERE customer_id = '" + customer + "';"
      const table = one('#grid')!
      table.replaceChildren()
      const off = blocked(card)
      one('#row-message')!.textContent = off
        ? '0 rows. This peer never received these orders and cannot serve them to its clients.'
        : orders[customer].length + ' rows. This peer can read and update these orders.'
      if (!off) {
        const data = document.createElement('table')
        for (const [i, values] of [['ID', 'Market', 'Status'], ...orders[customer]].entries()) {
          const tr = data.insertRow()
          for (const v of values) {
            const el = document.createElement(i ? 'td' : 'th')
            el.textContent = v
            tr.append(el)
          }
        }
        table.append(data)
      }
      result.showModal()
    })
  one('#result .close')!.addEventListener('click', () => result.close())
  update()
}
