import { icons, launchFields } from '../../controls'
import { activeConsoleProfile, needsMoreVram, presetHistory } from '../../graphics-presets'
import { t } from '../../i18n'
import { getFieldDimState, isBusyProcess, isNvidiaGpu, renderSegmentedHtml, selectedFrameGenProvider, settingValue, tx } from '../../render'
import { state } from '../../state'
import { esc } from '../../ui'

export const consoleField = launchFields.find(field => field.key === 'console')!

export function renderConsoleProfileControl(): string {
  const current = activeConsoleProfile()
  const gated = current !== 'ps5-pro' && needsMoreVram('ps5-pro')
  const options = consoleField.choices!.map(([value, label]) =>
    gated && value === 'ps5-pro' ? { value, label, disabled: true, title: 'Needs 12 GB VRAM' } : { value, label })
  const control = renderSegmentedHtml('option', 'console', current, options, state.hardwarePending || !state.settingsLoaded)
  const undo = state.tab === 'Settings' && presetHistory()?.undo?.launch.console
  return `<div>${control}
    ${gated ? `<div class="quick-hint">${tx('Needs 12 GB VRAM')}</div>` : ''}
    ${undo ? `<button type="button" class="link-btn" data-action="undo-preset">${tx('Undo')}</button>` : ''}
  </div>`
}

function renderDlssRuntimeCallouts(): string {
  if (!state.runtimesChecked) return ''
  const dlssAvailable = !getFieldDimState('ray_reconstruction').disabled
  const fg = settingValue('frame_generation')
  const fgActive = fg !== 'default' && fg !== 'off'
  const wantsXess = settingValue('upscaler') === 'xess' || (fgActive && settingValue('frame_generator') === 'xess')
  const features = [
    { enabled: isNvidiaGpu() && !state.config.linux && settingValue('neural_rendering') === 'on',
      id: state.hardware?.arch === 'blackwell' ? 'dlss-nr' : 'dlss-nr-compat', label: t('Neural Rendering (DLSS 5)') },
    { enabled: isNvidiaGpu() && settingValue('frame_warp') === 'on', id: 'dlss-latewarp', label: t('Reflex 2 Frame Warp') },
    { enabled: wantsXess, id: 'xess', label: 'Intel XeSS 3.0.2' },
    { enabled: dlssAvailable && settingValue('ray_reconstruction') === 'on', id: 'dlss-rr', label: t('DLSS Ray Reconstruction') },
    // The frame generator row already offers a single install for its entire stack.
    { enabled: dlssAvailable && state.config.launch.dlssInt8 !== 'off' && selectedFrameGenProvider() !== 'int8',
      id: 'dlss-int8', label: t('DLSS INT8 Accelerator') },
  ]
  const unavailable = !state.config.paths.larpExe
  const disabled = unavailable || state.runtimeBusy || isBusyProcess() || state.updateInstalling
  return features
    .filter(({ enabled, id }) => enabled && state.packages.some(pkg => pkg.id === id && pkg.status === 'Missing'))
    .map(({ id, label }) => `
      <div class="callout" role="note">
        <div class="callout-body">
          <span class="callout-icon">${icons.info}</span>
          <p class="callout-text">${tx('Install {0} to use this option.', label)}</p>
        </div>
        <div class="callout-actions">
          <button type="button" class="btn sm primary" data-runtime="${esc(id)}" data-unavailable="${unavailable}"${disabled ? ' disabled' : ''}>
            ${icons.download}<span>${tx('Install {0}', label)}</span>
          </button>
        </div>
      </div>`)
    .join('')
}

export { renderDlssRuntimeCallouts }
