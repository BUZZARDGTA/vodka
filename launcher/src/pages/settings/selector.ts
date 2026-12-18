import { t } from '../../i18n'
import {
  el, formatSliderReadout, getFieldDimState, isIntelGpu, isNvidiaGpu,
  selectedFrameGenProvider, settingValue, tx,
} from '../../render'
import { state } from '../../state'
import { esc } from '../../ui'
import { bindingDefaults, defaultKeys } from './bindings'
import { settingCopy } from './copy'

const radioSelector = '[role=radio], .theme-chip'
const choices = (row: Element) => [...row.querySelectorAll<HTMLButtonElement>(radioSelector)]
const checked = (item: Element) => item.matches('[aria-checked=true], [aria-pressed=true]')

function switchLabels(key: string): string[] {
  if (key === 'hidePipelineBanner') return [t('Shown'), t('Hidden')]
  if (key === 'autoMinimize') return [t('Keep open'), t('Minimize launcher')]
  return [t('Off'), t('On')]
}

export function prepareRow(row: HTMLElement, key: string): void {
  const copy = settingCopy[key]
  const label = row.querySelector<HTMLElement>('.setting-label')
  if (!label) return
  row.tabIndex = -1
  row.id = 'row-' + key
  if (copy) {
    label.textContent = t(copy.label)
    if (copy.tag) label.insertAdjacentHTML('afterend', `<small class="row-tag">${tx(copy.tag)}</small>`)
    row
      .querySelector('[role=radiogroup], [role=switch], .slider-input, select')
      ?.setAttribute('aria-label', t(copy.label))
  }
  row.setAttribute('role', 'group')
  row.setAttribute('aria-label', label.textContent ?? key)
  if (key === 'aimSensitivity' && !state.bindingsState?.nativeAim) {
    row.classList.add('is-dimmed')
    row.querySelectorAll('input').forEach((input) => {
      input.disabled = true
    })
  }
  const control = row.querySelector<HTMLElement>('.segmented, .select-wrap, .switch, .theme-presets-inline')
  if (!control) return
  const container = document.createElement('div')
  container.className = 'picker'
  const button = (dir: number) => `<button type="button" class="step" tabindex="-1" data-step="${dir}"
      aria-label="${tx(dir < 0 ? 'Previous' : 'Next')}">${dir < 0 ? '‹' : '›'}</button>`
  control.before(container)
  container.innerHTML =
    button(-1) +
    '<div class="choice"><span></span><div class="pips" aria-hidden="true"></div></div>' +
    button(1)
  container.querySelector('.choice')!.prepend(control)
  const items = choices(row)
  if (state.definitions.get(key)?.advanced) {
    const baseline = row.querySelector('[data-seg-value="default"], option[value="default"]')
    if (baseline) baseline.textContent = t('Console')
  }
  if (key === 'upscaler') {
    const taau = items.find((item) => item.dataset.segValue === 'off')
    if (taau) {
      taau.textContent = 'TAAU'
      control.append(taau)
    }
  }
  const labels: Record<string, string[]> = {
    texture_detail: ['High', 'Medium', 'Low'],
    reflex: ['Auto', 'Off', 'On', 'On + Boost'],
    prompts: ['Auto', 'Keyboard', 'Xbox', 'PlayStation'],
    vehicleAutoCenter: ['1.5 s', 'Off', 'Console'],
  }
  if (key === 'frame_rate' && items.length) items[0].textContent = t('Auto ({0})', 60)
  items.forEach((item, index) => {
    if (labels[key]?.[index]) item.textContent = t(labels[key][index])
  })
  syncPicker(row)
}

export function syncPicker(row: HTMLElement): void {
  const picker = row.querySelector<HTMLElement>('.picker')
  if (!picker) return
  const items = choices(row)
  const select = picker.querySelector('select')
  const toggle = picker.querySelector('input')
  const index = select ? select.selectedIndex : toggle ? Number(toggle.checked) : items.findIndex(checked)
  const custom = row.dataset.rowKey === 'preset' && index < 0
  const count = select ? select.length : toggle ? 2 : items.length + Number(custom)
  const caption = picker.querySelector<HTMLElement>('.choice > span:last-of-type')!
  caption.textContent = toggle
    ? switchLabels(row.dataset.rowKey!)[index]
    : select
      ? ((row.dataset.rowKey === 'upscaler_mode'
          ? select.selectedOptions[0]?.textContent?.split(' · ')[0]
          : select.selectedOptions[0]?.textContent) ?? '')
      : index < 0
        ? t('Custom')
        : ''
  const pips = picker.querySelector<HTMLElement>('.pips')!
  pips.innerHTML =
    count > 16
      ? ''
      : Array.from(
          { length: count },
          (_, i) => `<i class="${(custom ? count - 1 : index) === i ? 'on' : ''}"></i>`,
        ).join('')
  const disabled = toggle?.disabled ?? select?.disabled ?? items.every((item) => item.disabled)
  picker.querySelectorAll<HTMLButtonElement>('.step').forEach((btn) => {
    btn.disabled = disabled
  })
  picker.classList.toggle('locked', disabled)
}

export function stepRow(row: HTMLElement, dir: number): void {
  const items = choices(row).filter((item) => !item.disabled)
  const select = row.querySelector('select')
  const input = row.querySelector('input')
  if (items.length) {
    const index = items.findIndex(checked)
    items[index < 0 ? (dir > 0 ? 0 : items.length - 1) : (index + dir + items.length) % items.length].click()
  } else if (select && !select.disabled) {
    const options = [...select.options].filter((option) => !option.disabled)
    if (!options.length) return
    const index = options.findIndex((option) => option.selected)
    options[(index + dir + options.length) % options.length].selected = true
    select.dispatchEvent(new Event('change', { bubbles: true }))
  } else if (input && !input.disabled) {
    if (input.type === 'checkbox') input.click()
    if (input.type === 'range') {
      input.stepUp(dir)
      input.dispatchEvent(new Event('input', { bubbles: true }))
      input.dispatchEvent(new Event('change', { bubbles: true }))
    }
  }
}

function defaultText(row: HTMLElement, key: string): string {
  if (Object.hasOwn(defaultKeys, key)) return defaultKeys[key].join(' / ') || t('Off')
  const launch = state.boot.defaultLaunch
  const value = Object.hasOwn(launch, key)
    ? launch[key as keyof typeof launch]
    : Object.hasOwn(bindingDefaults, key)
      ? bindingDefaults[key as keyof typeof bindingDefaults]
      : undefined
  if (typeof value === 'boolean') return switchLabels(key)[Number(value)]
  if (key === 'rememberWindowState') return t('On')
  if (key === 'theme') return t('Ember')
  if (key === 'preset') return t('Balanced')
  if (row.querySelector('[data-slider]')) return formatSliderReadout(key, 'default').text
  if (row.querySelector('[data-title-switch]')) return t('Off')
  const option = [...row.querySelectorAll('option')].find((o) => o.value === (value ?? 'default'))
  if (option) return option.textContent ?? ''
  const item = choices(row).find((button) =>
    Object.values(button.dataset).includes(String(value ?? 'default')),
  )
  if (item) return item.textContent?.trim() ?? ''
  if (value != null && value !== '') return String(value)
  return row.querySelector('.revert-btn') ? t('Auto') : ''
}

function frameGeneratorNotes(key: string): { info: string[]; warn: string[] } {
  const info: string[] = []
  const warn: string[] = []
  if (key !== 'frame_generator' && key !== 'frame_generation') return { info, warn }
  const fg = settingValue('frame_generation')
  if (fg === 'default' || fg === 'off') return { info, warn }
  const gen = settingValue('frame_generator')
  const nonDlss = gen === 'fsr' || gen === 'xess' || (!isNvidiaGpu() && gen === 'default')
  if (gen === 'fsr' || (!isNvidiaGpu() && gen === 'default')) {
    info.push(t('FSR Frame Generation supports 2× only.'))
  } else if (gen === 'xess' && !isIntelGpu()) {
    info.push(t('Intel XeSS Frame Generation runs at 2× on NVIDIA/AMD GPUs (3×/4× require Intel Arc).'))
  } else {
    const provider = selectedFrameGenProvider()
    if (provider === 'unlocker' && settingCopy.useMfgUnlocker?.description) {
      info.push(t(settingCopy.useMfgUnlocker.description))
    } else if (provider === 'int8' && settingCopy.dlssInt8?.description) {
      info.push(t(settingCopy.dlssInt8.description))
    }
  }
  if (nonDlss && settingValue('frame_warp') === 'on') {
    warn.push(t('Frame Warp with Frame Generation requires DLSS Frame Generation.'))
  }
  return { info, warn }
}

export function showRow(row?: HTMLElement): void {
  const info = el('row-info')
  if (!info) return
  const announcement = el('row-announcement')!
  const previous = document.querySelector('.setting-row.focused')
  previous?.classList.remove('focused')
  const inspector = info.closest<HTMLElement>('.inspector')
  if (inspector && inspector.dataset.rowKey !== row?.dataset.rowKey) {
    inspector.scrollTop = 0
    if (row) inspector.dataset.rowKey = row.dataset.rowKey
    else delete inspector.dataset.rowKey
  }
  if (!row) {
    info.replaceChildren()
    announcement.textContent = ''
    return
  }
  row.classList.add('focused')
  const key = row.dataset.rowKey!
  const copy = settingCopy[key]
  const hint = getFieldDimState(key).offHint
  const original = row.querySelector<HTMLElement>('.setting-desc')?.textContent?.trim()
  const platformHint =
    (key === 'gameDir' && state.config.linux) || (key === 'dsInput' && state.config.launch.dsInput === 'sdl')
  const description =
    !platformHint && copy?.description
      ? t(copy.description)
      : state.definitions.get(key)?.advanced
        ? t(settingCopy.experimental.description!)
        : original || t(state.definitions.get(key)?.description ?? '')
  const reason =
    key === 'aimSensitivity' && !state.bindingsState?.nativeAim
      ? t('Turn on Raw mouse aim first.')
      : (hint ?? (row.classList.contains('is-dimmed') ? original || t('Unavailable') : ''))
  const meters = Object.entries(copy?.impact ?? {})
    .map(
      ([label, n]) =>
        `<div class="cost">${tx(label)}<span class="meter" aria-label="${n}/3">${[1, 2, 3].map((i) => `<i class="${i <= n ? 'on' : ''}"></i>`).join('')}</span></div>`,
    )
    .join('')
  const fallback = defaultText(row, key)
  const fact = key === 'upscaler_mode' ? row.querySelector('select')?.selectedOptions[0]?.textContent : ''
  const input = row.querySelector('input')
  const value = choices(row).find(checked)?.textContent?.trim()
    || row.querySelector('.choice > span:last-of-type')?.textContent?.trim()
    || input?.getAttribute('aria-valuetext') || input?.value
    || [...row.querySelectorAll('.kb-pill-key')].map(button => button.textContent).join(' / ')
    || (Object.hasOwn(defaultKeys, key) ? t('Off') : '')
  const label = row.querySelector('.setting-label')?.textContent?.trim() ?? ''
  const fgNotes = key === 'frame_generator' || key === 'frame_generation' ? frameGeneratorNotes(key) : undefined
  const summary = value ? label + ' · ' + value : label
  if (announcement.textContent !== summary) announcement.textContent = summary
  info.innerHTML = `<h2>${esc(label)}</h2>
    ${description && description !== reason ? `<p>${esc(description)}</p>` : ''}
    ${fact ? `<p>${esc(fact)}</p>` : ''}
    ${fgNotes?.info.map(note => `<p class="context-note">${esc(note)}</p>`).join('') ?? ''}
    ${meters ? `<div class="costs">${meters}</div>` : ''}
    ${reason ? `<p class="reason">${esc(reason)}</p>` : ''}
    ${fgNotes?.warn.filter(note => note !== reason).map(note => `<p class="reason">${esc(note)}</p>`).join('') ?? ''}
    ${fallback ? `<div class="factory">${tx('Default')} <b>${esc(fallback)}</b></div>` : ''}`
  if (
    key === 'upscaler_mode' &&
    original === t('Series S DLAA requires DLSS and a resolution up to 2560×1440.')
  ) {
    const note = document.createElement('p')
    note.textContent = original
    info.append(note)
  }
  for (const extra of row.querySelectorAll('.quick-hint, .setting-desc ~ .setting-desc'))
    info.append(extra.cloneNode(true))
}

export function rowShortcut(event: KeyboardEvent): boolean {
  if (event.ctrlKey || event.altKey || event.metaKey || event.shiftKey) return false
  const target = event.target as HTMLElement
  if (target.closest('input:not([type=range],[type=checkbox]), textarea, [contenteditable], :popover-open'))
    return false
  const rows = [...document.querySelectorAll<HTMLElement>('#settings-content .setting-row')].filter(
    (r) => r.getClientRects().length,
  )
  const focused = document.activeElement?.closest<HTMLElement>('#settings-content .setting-row')
  const index = focused ? rows.indexOf(focused) : rows.findIndex((r) => r.classList.contains('focused'))
  const row = rows[index]
  if (!row) return false
  const key = event.key
  if (focused && !row.classList.contains('focused') && /^(Arrow|Enter|r$)/i.test(key)) showRow(row)
  if (key === 'ArrowUp' || key === 'ArrowDown') {
    const next = rows[(index + (key === 'ArrowUp' ? -1 : 1) + rows.length) % rows.length]
    next.focus({ preventScroll: true })
    next.scrollIntoView({ block: 'nearest' })
  } else if (key.toLowerCase() === 'r') {
    row.querySelector<HTMLButtonElement>('.revert-btn, [data-clear-path]')?.click()
  } else if (key === 'ArrowLeft' || key === 'ArrowRight' || key === 'Enter') {
    if (target.closest('[role=tablist]') && target.matches(':focus-visible')) return false
    if (key !== 'Enter' && !row.querySelector('.picker, input[type=range]')) return false
    if (key === 'Enter' && target.closest('button,select')) return false
    if (key === 'Enter' && !row.querySelector('.picker')) {
      const action = row.querySelector<HTMLElement>(
        '[data-kb-capture], .sub-link, [data-pick], button:not(.revert-btn), input',
      )
      if (action instanceof HTMLInputElement) action.focus()
      else action?.click()
    } else
      stepRow(
        row,
        (key === 'ArrowLeft' ? -1 : 1) * (document.documentElement.dir === 'rtl' && key !== 'Enter' ? -1 : 1),
      )
  } else return false
  event.preventDefault()
  return true
}
