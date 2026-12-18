import { evaluateConfigFit, fitSignature, trimEdits, type ConfigFit } from './budget'
import { icons } from './controls'
import {
  activeConsoleProfile, applyPreset, clearPresetHistory, consoleProfileEdit,
  graphicsPresets, matchesPreset, presetUndo, type GraphicsPreset,
} from './graphics-presets'
import { getLanguage } from './i18n'
import { tx } from './render'
import { state } from './state'
import { views } from './views'
import './vram-fit.css'

const storageKey = 'vodka.dismissedVramFit'
let dismissed: string | null = null
try { dismissed = localStorage.getItem(storageKey) } catch { /* session only */ }
let lastTrim: { signature: string; dataDir: string; undo: GraphicsPreset } | undefined

// Identical fit signatures can belong to different profiles.
export function clearTrimUndo(profileChanged = false): void {
  if (profileChanged) clearPresetHistory()
  lastTrim = undefined
}

function rememberDismissal(signature: string | null) {
  dismissed = signature
  try {
    if (signature) localStorage.setItem(storageKey, signature)
    else localStorage.removeItem(storageKey)
  } catch { /* session only */ }
}

function fitValues() {
  return { ...state.values, ...state.pendingSettingWrites }
}

function signature() {
  return fitSignature(state.hardware, state.config, fitValues())
}

export function currentFit(): ConfigFit {
  // Hardware detection and the first settings read race at startup. Don't
  // discard a dismissal or offer to trim based on temporary defaults.
  const hardware = state.settingsLoaded && !state.hardwarePending ? state.hardware : undefined
  if (hardware) {
    const key = signature()
    if (dismissed && dismissed !== key) rememberDismissal(null)
    if (lastTrim && (lastTrim.signature !== key || lastTrim.dataDir !== state.config.paths.dataDir)) lastTrim = undefined
  }
  return evaluateConfigFit(hardware, state.config, fitValues(), state.vramObserved)
}

function number(value: number) {
  return value.toLocaleString(getLanguage(), { minimumFractionDigits: 1, maximumFractionDigits: 1 })
}

function reasonText({ key, params }: ConfigFit['reasons'][number]) {
  return tx(key, ...params.map(value => Number.isFinite(Number(value)) ? number(Number(value)) : value))
}

function hintShowsWarning(fit: ConfigFit): boolean {
  return fit.verdict === 'over' && !dismissed && !lastTrim
}

export function renderFitBar(fit: ConfigFit): string {
  if (!fit.budget_gb) return ''
  const reasons = hintShowsWarning(fit) ? fit.reasons.slice(1) : fit.reasons
  const scale = Math.max(fit.estimated_gb, fit.total_vram_gb, fit.budget_gb)
  const last = fit.observed
  const uncertainty = last ? 0.15 : 0.3
  const range = tx('About {0}-{1} GB of ~{2} GB', number(fit.estimated_gb - uncertainty),
    number(fit.estimated_gb + uncertainty), number(fit.budget_gb))
  const history = last && tx(last.maxPressureLevel <= 1 && last.overTargetSamples * 100 <= last.totalSamples
    ? 'Last run: {0} GB peak of {1} GB (no memory slowdowns)'
    : 'Last run: {0} GB peak of {1} GB (memory pressure seen)',
    number(last.peakUsedMb / 1024), number(fit.budget_gb))
  const detail = fitValues().texture_detail
  const verdict = ['1 level down', '2 levels down'].includes(detail) ? tx('Fits.') : tx('Fits. Full texture detail.')
  const percent = (gb: number) => 100 * gb / scale
  // Keep all contributors visible even if the estimate exceeds physical memory.
  const shade = (index: number) => '--shade:' + [78, 48, 100, 59, 90, 52, 100, 66][index] + '%'
  const parts = fit.segments.map((part, index) =>
    `<i style="width:${percent(part.gb)}%;${shade(index)}"></i>`).join('')
  const legend = fit.segments.map((part, index) =>
    `<span style="${shade(index)}">${tx(part.labelKey)} <bdi>${number(part.gb)}</bdi></span>`).join('')
  return `<div class="fit-meter ${fit.verdict}">
    <div class="fit-summary"><strong>${tx('Approx. VRAM fit')}</strong>
      <span>${range}</span>
    </div>
    <div class="fit-track" aria-hidden="true" style="--limit:${percent(fit.budget_gb)}%">${parts}</div>
    ${history ? `<div class="fit-history">${history}</div>` : ''}
    ${fit.verdict === 'fits' ? `<div class="fit-reason">${verdict}</div>` : ''}
    <div class="fit-legend">${legend}</div>
    ${reasons.map(reason => `<div class="fit-reason">${reasonText(reason)}</div>`).join('')}
  </div>`
}

// Try a smaller texture adjustment before changing profiles. Keep the tier and frame generation
// whenever possible and commit the whole trim as one undoable settings batch.
function lowerTier(fit: ConfigFit) {
  const presets = graphicsPresets()
  const active = presets.findIndex(matchesPreset)
  const profile = activeConsoleProfile()
  if (active < 0 && profile !== 'ps5-pro') return undefined // Custom: use granular trims.

  const edit: GraphicsPreset = { launch: {}, settings: {} }
  const measure = () => evaluateConfigFit(state.hardware,
    { ...state.config, launch: { ...state.config.launch, ...edit.launch } },
    { ...fitValues(), ...edit.settings }, state.vramObserved)
  let result = fit
  for (const action of fit.trim_actions) {
    if (action.key !== 'texture_detail') continue
    edit.settings.texture_detail = action.value
    if (measure().verdict !== 'over') return edit
  }
  delete edit.settings.texture_detail
  for (const id of profile === 'ps5-pro' ? ['series-x', 'series-s'] : profile === 'series-x' ? ['series-s'] : []) {
    const profileEdit = consoleProfileEdit(id)
    Object.assign(edit.launch, profileEdit.launch)
    Object.assign(edit.settings, profileEdit.settings)
    result = measure()
    if (result.verdict !== 'over') return edit
  }
  for (let i = active - 1; i >= 0; i--) {
    for (const [key, value] of Object.entries(presets[i].settings)) {
      if (key !== 'frame_generator' && key !== 'frame_generation') edit.settings[key] = value
    }
    result = measure()
    if (result.verdict !== 'over') return edit
  }
  return result.estimated_gb < fit.estimated_gb ? edit : undefined
}

export function renderFitHint(fit = currentFit()): string {
  const over = hintShowsWarning(fit)
  if (!fit.budget_gb || (!lastTrim && !over)) return ''
  return `<div class="fit-hint${over ? ' over' : ''}">
    <span>${over ? reasonText(fit.reasons[0]) : tx('Graphics settings trimmed.')}</span>
    ${lastTrim ? `<button type="button" class="link-btn" data-action="undo-fit">${tx('Undo')}</button>`
      : fit.trim_actions.length ? `<button type="button" class="link-btn" data-action="trim-fit">${tx('Trim to fit')}</button>` : ''}
    <button type="button" class="btn sm ghost icon-only" data-action="dismiss-fit" aria-label="${tx('Dismiss')}">${icons.close}</button>
  </div>`
}

export function handleFitAction(action: 'trim-fit' | 'undo-fit' | 'dismiss-fit') {
  if (!state.settingsLoaded || state.hardwarePending || !state.hardware || state.editingProfile) return
  const fit = currentFit()
  if (action === 'dismiss-fit') {
    if (fit.verdict === 'over') rememberDismissal(signature())
    lastTrim = undefined
  } else if (action === 'undo-fit' && lastTrim) {
    applyPreset(lastTrim.undo)
    lastTrim = undefined
  } else if (action === 'trim-fit' && fit.verdict === 'over' && fit.trim_actions.length && !lastTrim) {
    const tier = lowerTier(fit)
    clearPresetHistory()
    const { apply, undo } = tier ? { apply: tier, undo: presetUndo(tier) }
      : trimEdits(state.config, fitValues(), fit.trim_actions)
    applyPreset(apply)
    lastTrim = { signature: signature(), dataDir: state.config.paths.dataDir, undo }
  }
  views.updateQuickGraphics()
}
