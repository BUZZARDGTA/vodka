// PS5 Pro preset callout, adapted from recompdev/tequila v0.3.0 49973e7
// (GPL-3.0). Its actions live in ps5-pro-preset.ts.
import { icons } from '../../controls'
import { t } from '../../i18n'
import { isNvidiaGpu, profileEditBlocked, tx } from '../../render'
import { state } from '../../state'

let busy = false

function setPs5ProBusy(value: boolean): void {
  busy = value
}

function ps5ProBlocked(): boolean {
  return busy || state.hardwarePending || !state.settingsLoaded || !state.config.paths.dataDir || profileEditBlocked()
}

function upscalingSummary(nvidia: boolean): string {
  return nvidia
    ? t('DLSS Quality, Ray Reconstruction and Reflex Boost, frame generation off')
    : t('FSR Quality, frame generation off')
}

function renderPs5ProPreset(): string {
  if (state.hardwarePending) return ''
  const disabled = ps5ProBlocked() ? ' disabled' : ''
  return `<div class="callout ps5-pro-preset" role="note">
      <div class="callout-body">
        <span class="callout-icon">${icons.spark}</span>
        <p class="callout-text">
          <strong>${tx('PS5 Pro preset')}</strong> <span class="fit-badge">${tx('Heavy VRAM')}</span><br>
          ${tx('High console-style detail aimed at 60 FPS with {0}: ultra BVH and vehicle textures, high global illumination, reflections, water and lighting, tuned shadows and volumetrics, and 150% draw distance. Made for GPUs with 12 GB of VRAM or more.', upscalingSummary(isNvidiaGpu()))}<br>
          ${tx('Replaces your graphics settings and keeps window, HDR, overlay and controller choices. Restore brings back your exact previous settings.ini for this profile until you select another profile.')}
        </p>
      </div>
      <div class="callout-actions">
        <button type="button" class="btn sm primary" id="apply-ps5-pro-preset" data-action="apply-ps5-pro-preset"${disabled}>
          ${icons.spark}<span>${tx('Apply PS5 Pro preset')}</span>
        </button>
        ${state.settingsBackup ? `<button type="button" class="btn sm" id="restore-settings-backup" data-action="restore-settings-backup"${disabled}>
          ${icons.revert}<span>${tx('Restore previous settings')}</span>
        </button>` : ''}
      </div>
    </div>`
}

export { ps5ProBlocked, renderPs5ProPreset, setPs5ProBusy }
