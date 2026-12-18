import { el, tx } from './render'
import { state } from './state'
import type { CoreMismatch } from './types'
import { esc } from './ui'

function pairKey(pair: CoreMismatch): string {
  return `vodka.keep-core.${pair.launcherBuild}.${pair.selectedBuild}`
}

export function updateCoreMismatch(pair: CoreMismatch | null): void {
  let show = pair ?? undefined
  if (pair) {
    const key = pairKey(pair)
    try {
      if (localStorage.getItem(key) === '1') state.keptCorePair = key
    } catch { /* The in-memory choice still applies when storage is disabled. */ }
    if (state.keptCorePair === key) show = undefined
  }
  state.coreMismatch = show
  drawCoreMismatch()
}

export function keepSelectedCore(pair: CoreMismatch): void {
  if (pair !== state.coreMismatch) return
  state.keptCorePair = pairKey(pair)
  try { localStorage.setItem(state.keptCorePair, '1') } catch { /* session only */ }
  updateCoreMismatch(null)
  state.runtimeAuto?.changed()
}

export function drawCoreMismatch(): void {
  const host = el('core-mismatch')
  if (!host) return
  const pair = state.coreMismatch
  host.hidden = !pair
  if (!pair) {
    host.replaceChildren()
    return
  }
  const disabled = state.pairingBusy ? ' disabled' : ''
  host.innerHTML = `
    <div>
      <strong>${tx('Launcher and core builds differ. Shader preparation may fail.')}</strong>
      <div>${tx('VODKA core')} (${esc(pair.selectedBuild)}) · <bdi>${esc(pair.selected)}</bdi></div>
      <div>${tx('Launcher')} (${esc(pair.launcherBuild)}) · ${pair.bundled
        ? `<bdi>${esc(pair.bundled)}</bdi>`
        : tx('No matching bundled vodka.exe found.')}</div>
    </div>
    <div class="notice-actions">
      <button class="btn sm primary" data-core="${pair.bundled ? 'switch' : 'pick'}"${disabled}>${pair.bundled ? tx('Use bundled vodka.exe') : tx('Locate core')}</button>
      <button class="btn sm" data-core="keep"${disabled}>${tx('Keep selected core')}</button>
    </div>`
}
