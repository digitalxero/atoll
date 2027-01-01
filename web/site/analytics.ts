// First-party integration of the documented browser /count endpoint:
// https://www.goatcounter.com/help/pixel
// No vendor script, visitor storage, screen data or client identifiers.
declare const GOATCOUNTER_ENDPOINT: string

function analytics() {
  const script = document.currentScript as HTMLScriptElement | null
  const path = script?.dataset.analyticsPath
  const optedOut = () =>
    navigator.doNotTrack === '1' ||
    navigator.doNotTrack === 'yes' ||
    (window as Window & { doNotTrack?: string }).doNotTrack === '1' ||
    (navigator as Navigator & { globalPrivacyControl?: boolean }).globalPrivacyControl === true

  if (
    !GOATCOUNTER_ENDPOINT ||
    location.protocol !== 'https:' ||
    location.hostname !== 'atoll.digitalxero.dev' ||
    location.port ||
    window.top !== window ||
    optedOut() ||
    !path?.startsWith('/atoll/') ||
    document.documentElement.hasAttribute('data-atoll-analytics')
  )
    return
  // Guard against accidental duplicate script inclusion, for this document only.
  document.documentElement.setAttribute('data-atoll-analytics', '')

  function send(name: string, event = false, referrer = '', query = '') {
    try {
      if (optedOut()) return
      const params = new URLSearchParams({ p: name, r: referrer })
      if (event) params.set('e', 'true')
      if (query) params.set('q', '?' + query)
      const url = GOATCOUNTER_ENDPOINT + '?' + params
      // GoatCounter accepts a bodyless POST with the same query as GET.
      // No per-hit random ID is needed: fallback GETs explicitly bypass caches.
      try {
        if (navigator.sendBeacon?.(url)) return
      } catch {
        // A blocked beacon must not prevent a best-effort fallback.
      }
      void fetch(url, {
        mode: 'no-cors',
        credentials: 'omit',
        referrerPolicy: 'no-referrer',
        keepalive: true,
        cache: 'no-store',
      }).catch(() => {})
    } catch {
      // Analytics is optional, including when offline or blocked.
    }
  }

  let incoming = ''
  try {
    const referrer = new URL(document.referrer)
    if (referrer.protocol === 'https:' || referrer.protocol === 'http:') incoming = referrer.origin
  } catch {
    // Empty and non-HTTP referrers have no origin to report.
  }

  const campaign = new URLSearchParams()
  const search = new URLSearchParams(location.search)
  for (const key of ['utm_source', 'utm_medium', 'utm_campaign', 'utm_term', 'utm_content', 'ref']) {
    const values = search.getAll(key)
    // Only short, non-personal campaign labels; reject URLs, emails, free text,
    // duplicate parameters and oversized values instead of forwarding fragments.
    if (values.length === 1 && /^[a-z0-9][a-z0-9_-]{0,63}$/i.test(values[0])) campaign.set(key, values[0])
  }

  let started = false
  const start = () => {
    if (started || document.visibilityState !== 'visible') return
    started = true
    document.removeEventListener('visibilitychange', start)
    send(path!, false, incoming, campaign.toString())
    // GoatCounter's campaign widget uses utm_campaign and utm_source/ref.
    // Explicit events make every accepted parameter visible in its Events view.
    for (const [key, value] of campaign) send('atoll-' + key.replaceAll('_', '-') + '-' + value, true)
  }
  document.addEventListener('visibilitychange', start)
  start()

  const events = new Set(['repo-gitlab', 'repo-github', 'docs', 'discord', 'demo'])
  function classify(link: HTMLAnchorElement) {
    const override = link.dataset.analytics
    if (override !== undefined) return events.has(override) ? override : undefined
    const url = new URL(link.href)
    if (url.protocol !== 'https:' && url.protocol !== 'http:') return
    const host = url.hostname
    const route = url.pathname
    if (host === 'gitlab.com' && /^\/digitalxero\/atoll(?:\/|$)/i.test(route)) return 'repo-gitlab'
    if (host === 'github.com' && /^\/(digitalxero|djgilcrease)(?:\/|$)/i.test(route)) return 'repo-github'
    if (host === 'discord.gg' || (host === 'discord.com' && /^\/invite(?:\/|$)/i.test(route)))
      return 'discord'
    if (/(?:^|\/)(docs?|documentation)(?:\/|\.|$)/i.test(route) || host.startsWith('docs.')) return 'docs'
    if (/(?:^|\/)demo(?:\/|\.|$)/i.test(route) || host.startsWith('demo.')) return 'demo'
  }
  // One delegated handler shared by primary/keyboard clicks and middle clicks.
  // Filtering by event type AND button prevents paired click/auxclick counts.
  const click = (event: MouseEvent) => {
    try {
      if (!started || (event.type === 'click' ? event.button !== 0 : event.button !== 1)) return
      const link =
        event.target instanceof Element ? event.target.closest<HTMLAnchorElement>('a[href]') : null
      if (!link) return
      const kind = classify(link)
      if (kind) send('atoll-click-' + kind, true)
    } catch {
      // Neither a malformed link nor a blocked request may affect navigation.
    }
  }
  document.addEventListener('click', click, { passive: true })
  document.addEventListener('auxclick', click, { passive: true })
}

try {
  analytics()
} catch {
  // Leave site navigation, copy buttons and interactive examples independent.
}
