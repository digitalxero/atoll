import { useEffect, useRef } from 'preact/hooks'

// A toroidal bundle of optical fibers. Its three twists correspond to the peers.
// The expensive drawing is static. A write animates a short path on a second layer.
const tau = 2 * Math.PI
const width = 1560,
  height = 550
function point(t: number, phase: number, radius: number) {
  const a = phase + 3 * t + Math.sin(2 * t) * 0.36
  const r = 557 + Math.cos(a) * radius * 1.5 + Math.sin(3 * t) * 20
  return [
    width / 2 + r * Math.cos(t),
    285 +
      r * Math.sin(t) * 0.284 +
      radius * Math.sin(a) * 0.85 +
      35 * Math.sin(t * 3 + 0.29) -
      0.06 * r * Math.cos(t),
  ]
}
function setCanvas(canvas: HTMLCanvasElement, scale = 1.45) {
  canvas.width = width * scale
  canvas.height = height * scale
  const ctx = canvas.getContext('2d', { willReadFrequently: true })!
  ctx.scale(scale, scale)
  return ctx
}
function glow(ctx: CanvasRenderingContext2D, x: number, y: number, r: number, c: string) {
  const g = ctx.createRadialGradient(x, y, 0, x, y, r)
  g.addColorStop(0, c)
  g.addColorStop(0.4, c.slice(0, 7) + '28')
  g.addColorStop(1, c.slice(0, 7) + '00')
  ctx.fillStyle = g
  ctx.fillRect(x - r, y - r, r * 2, r * 2)
}
function draw(ctx: CanvasRenderingContext2D, mini: boolean) {
  let n = 991
  const random = () => {
    n = (Math.imul(n, 1664525) + 1013904223) >>> 0
    return n / 4294967296
  }
  ctx.globalCompositeOperation = 'lighter'
  for (let i = 0; i < 2100; i++) {
    const size = random() * 1.45
    ctx.fillStyle = 'rgba(130,170,255,' + random() * 0.56 + ')'
    ctx.fillRect(random() * width, random() * height, size, size)
  }
  for (let i = 0; i < 60; i++) {
    const [x, y] = point((tau * i) / 60, 0, 34)
    glow(ctx, x, y, 162, '#102fdf38')
  }
  const range = ctx.createLinearGradient(90, 130, 1390, 450)
  range.addColorStop(0, '#5e47fe')
  range.addColorStop(0.22, '#365cff')
  range.addColorStop(0.47, '#28dbff')
  range.addColorStop(0.71, '#3e5bff')
  range.addColorStop(1, '#8c47ff')
  const strands = mini ? 155 : 245
  for (let i = 0; i < strands; i++) {
    const phase = (tau * i) / strands
    const r = 60 + 10 * Math.sin(2 * phase) + 11 * Math.sin(phase * 3) + random() * 2
    ctx.strokeStyle = range
    ctx.globalAlpha = i % 11 === 0 ? 0.69 : 0.13 + random() * 0.16
    ctx.lineWidth = (i % 11 === 0 ? 1.05 : 0.62) * (mini ? 1.55 : 1)
    ctx.beginPath()
    for (let j = 0; j <= 610; j++) {
      const [x, y] = point((j / 610) * tau, phase, r)
      if (j === 0) ctx.moveTo(x, y)
      else ctx.lineTo(x, y)
    }
    ctx.stroke()
  }
  ctx.globalAlpha = 1
  ctx.globalCompositeOperation = 'source-over'
  for (let i = 0; i < (mini ? 6500 : 20000); i++) {
    const t = random() * tau
    const radius = 22 + random() ** 2 * 115
    const [x, y] = point(t, random() * tau, radius)
    const s = random() ** 3 * 1.75 + 0.26
    ctx.fillStyle = i % 3 === 0 ? '#86caff92' : i % 6 === 1 ? '#777fff86' : '#2e66e9a5'
    ctx.fillRect(x, y, s, s)
  }
  ctx.globalCompositeOperation = 'lighter'
  for (let i = 0; i < 34; i++) {
    const t = tau * random(),
      phase = tau * random(),
      r = random() * 80 + 15
    const [x, y] = point(t, phase, r)
    glow(ctx, x, y, 12, '#599effc0')
    ctx.lineWidth = 1.6
    ctx.strokeStyle = '#b5e8ff'
    ctx.beginPath()
    ctx.moveTo(x, y)
    const [xe, ye] = point(t + 0.014, phase, r)
    ctx.lineTo(xe, ye)
    ctx.stroke()
  }
}
const bases = new Map<boolean, HTMLCanvasElement>()
function paint(canvas: HTMLCanvasElement) {
  const mini = !!canvas.closest('.mini')
  const scale = mini ? 0.7 : 1.45
  let cached = bases.get(mini)
  if (!cached) {
    cached = document.createElement('canvas')
    draw(setCanvas(cached, scale), mini)
    bases.set(mini, cached)
  }
  canvas.width = cached.width
  canvas.height = cached.height
  canvas.getContext('2d')!.drawImage(cached, 0, 0)
}
export function Orbit({ event }: { event: number }) {
  const base = useRef<HTMLCanvasElement>(null),
    pulse = useRef<HTMLCanvasElement>(null)
  useEffect(() => {
    paint(base.current!)
  }, [])
  useEffect(() => {
    if (!event || matchMedia('(prefers-reduced-motion: reduce)').matches) return
    const ctx = setCanvas(pulse.current!)
    const start = performance.now()
    let frame = 0
    const tick = (time: number) => {
      const f = Math.min(1, (time - start) / 1420)
      ctx.clearRect(0, 0, width, height)
      if (f >= 1) return
      for (let i = 0; i < 3; i++) {
        const t = -Math.PI / 2 + (i * tau) / 3 + (f * tau) / 3
        const [x, y] = point(t, 0, 68)
        glow(ctx, x, y, 67, '#ffa672f7')
        ctx.lineCap = 'round'
        for (let j = 0; j < 35; j++) {
          const [sx, sy] = point(t - j * 0.007, 0, 68),
            [ex, ey] = point(t - (j + 1) * 0.007, 0, 68)
          ctx.strokeStyle = 'rgba(255,220,175,' + (1 - j / 35) + ')'
          ctx.lineWidth = 4 * (1 - j / 35)
          ctx.beginPath()
          ctx.moveTo(sx, sy)
          ctx.lineTo(ex, ey)
          ctx.stroke()
        }
        ctx.beginPath()
        ctx.arc(x, y, 4.8, 0, tau)
        ctx.fillStyle = 'white'
        ctx.fill()
      }
      frame = requestAnimationFrame(tick)
    }
    frame = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(frame)
  }, [event])
  return (
    <div class="orbit" aria-hidden="true">
      <canvas ref={base} />
      <canvas ref={pulse} />
    </div>
  )
}
