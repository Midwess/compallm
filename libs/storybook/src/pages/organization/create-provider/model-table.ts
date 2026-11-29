const priceFormatter = new Intl.NumberFormat('en-US', { maximumFractionDigits: 4, useGrouping: false })

export function price(value: string, catalogLabel?: string) {
  const label = catalogLabel ?? (value === '' ? 'Review rates' : `$${value}`)
  if (!/^\$\d+(?:\.\d+)?$/.test(label)) return label

  return `$${priceFormatter.format(label.slice(1) as `${number}`)}`
}
export { default as ProviderModels } from './model-table-ProviderModels.svelte'
