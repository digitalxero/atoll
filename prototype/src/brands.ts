import { brands } from './identities.ts'
export { brands, selectedBrand } from './identities.ts'
export type Brand = keyof typeof brands
export const designs = Object.keys(brands) as Brand[]
export const surfaces = { site: 'Website', console: 'Admin', identity: 'Brand' }
export type Surface = keyof typeof surfaces
export const views = Object.keys(surfaces) as Surface[]
export const sitePages = ['home', 'architecture', 'clients', 'enterprise'] as const
export const pages = ['home', 'peers', 'rules', 'sql', 'stream', 'telemetry', 'audit', 'recovery'] as const
export type Page = (typeof pages)[number]
export type SitePage = (typeof sitePages)[number]
export type Route = { inStudio: boolean; brand: Brand | 'studio'; surface: Surface; page: Page | SitePage }
export type Picks = Partial<Record<Surface, Brand>>
export type Assets = {
  marks: Record<Brand, string>
  logos: Record<Brand, string>
  art: Record<Exclude<Brand, 'signal'>, string>
  dots: string
  inline: boolean
}
declare global {
  interface Window {
    atollAssets: Assets
  }
}
export const assets = window.atollAssets
