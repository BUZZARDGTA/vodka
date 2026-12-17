// PS5 Pro preset, adapted from recompdev/tequila v0.3.0 49973e7 (GPL-3.0).
// The backend (settings.rs) picks DLSS, Ray Reconstruction and Reflex Boost on
// NVIDIA and FSR without them on AMD. It keeps the exact previous settings.ini
// in a backup bound to the profile, for one-click Restore until another
// profile is selected.
import { invoke } from '@tauri-apps/api/core'
import { setNotice } from './feedback'
import { t } from './i18n'
import { flushPendingWrites } from './pages/settings'
import { ps5ProBlocked, setPs5ProBusy } from './pages/settings/ps5-pro'
import { forkDefaultProfile, refreshSettingsBackup, saveConfig } from './persistence'
import { el, isNvidiaGpu } from './render'
import { state } from './state'
import type { Values } from './types'
import { views } from './views'
import { clearTrimUndo } from './vram-fit'

// Return to Default when the preset failed after the launcher forked it, so a
// failed apply never leaves an empty new profile selected.
async function undoFork(): Promise<void> {
  state.config.activeProfile = 'Default'
  views.refreshProfileControls()
  await saveConfig().catch(() => undefined) // saveConfig reports the error.
}

// Runs as a profile edit: path changes and debounced saves finish first, and
// profile switches, Play and updates wait until it ends. The values and VRAM
// fit update at once. A failed apply leaves settings.ini as it was.
async function replaceSettings(command: 'apply_ps5_pro_preset' | 'restore_settings_backup'): Promise<void> {
  if (ps5ProBlocked()) return
  const applying = command === 'apply_ps5_pro_preset'
  const focused = document.activeElement?.id
  setPs5ProBusy(true)
  state.editingProfile = true
  views.updateChrome()
  let forked = false
  try {
    if (state.pendingPaths?.size && (await Promise.all(state.pendingPaths)).includes(false)) return
    await flushPendingWrites()
    if (state.saveError) {
      setNotice(t('Save failed'), true)
      return
    }
    const dataDir = state.config.paths.dataDir
    // The preset writes non-default values, like any other edit of Default.
    if (applying && state.config.activeProfile === 'Default') {
      forkDefaultProfile()
      forked = true
      await saveConfig()
    }
    const profile = state.config.activeProfile
    const request = ++state.settingsRequest
    const args = applying ? { dataDir, profile, nvidia: isNvidiaGpu() } : { dataDir, profile }
    const run = state.settingsQueue.then(() => invoke<Values>(command, args))
    state.settingsQueue = run.then(() => undefined, () => undefined)
    const values = await run
    forked = false
    if (request === state.settingsRequest && dataDir === state.config.paths.dataDir) {
      state.values = values
      state.settingsLoaded = true
    }
    state.settingsBackup = applying
    clearTrimUndo()
    setNotice(applying
      ? t('PS5 Pro preset applied. Restore brings back your previous settings.ini.')
      : t('Previous settings.ini restored.'))
  } catch {
    if (forked) await undoFork()
    setNotice(applying ? t('Could not apply the PS5 Pro preset.') : t('Could not restore the previous settings.'), true)
  } finally {
    state.editingProfile = false
    setPs5ProBusy(false)
    void refreshSettingsBackup()
    views.updateChrome()
    views.refreshSettingsViewPreservingFocus()
    views.syncSettingsCounts()
    if (focused && document.activeElement === document.body) {
      (el(focused) ?? el('apply-ps5-pro-preset'))?.focus({ preventScroll: true })
    }
  }
}

export { replaceSettings }
