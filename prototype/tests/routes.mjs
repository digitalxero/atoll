export const brands = ['lagoon', 'signal', 'reef', 'meridian']
const views = [
  'site',
  'site/architecture',
  'site/clients',
  'site/enterprise',
  'identity',
  'console',
  'console/peers',
  'console/rules',
  'console/sql',
  'console/stream',
  'console/telemetry',
  'console/audit',
  'console/recovery',
]
export const atollRoutes = [
  '',
  'architecture',
  'clients',
  'enterprise',
  'brand',
  'admin',
  'admin/peers',
  'admin/rules',
  'admin/sql',
  'admin/stream',
  'admin/telemetry',
  'admin/audit',
  'admin/recovery',
]
export const routes = [
  ...atollRoutes,
  'studio/site',
  'studio/identity',
  'studio/console',
  ...brands.flatMap((b) => views.map((v) => b + '/' + v)),
]
