import assert from 'node:assert/strict'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { launcherScript, modules, statements } from './launcher-source.mjs'

// Run the real callout, its apply/restore handler and the shared profile
// guard with Tauri replaced.
const source = name => modules.find(file => file.fileName === name).statements
  .filter(node => !ts.isImportDeclaration(node) && !ts.isExportDeclaration(node))
const guards = statements.filter(node => ts.isFunctionDeclaration(node) &&
  ['profileEditBlocked', 'isBusyProcess'].includes(node.name?.text))
const script = launcherScript([...source('pages/settings/ps5-pro.ts'), ...source('ps5-pro-preset.ts'), ...guards]
  .map(node => node.getText()).join('\n'))

// The VM's arrays and objects have their own prototypes.
const plain = value => JSON.parse(JSON.stringify(value))

function fixture({ nvidia = true, backup = false, profile = 'Mine' } = {}) {
  const calls = []
  const app = {
    calls, hardwarePending: false, settingsLoaded: true, settingsBackup: backup, settingsRequest: 3,
    editingProfile: false, starting: false, stopping: false, runtimeBusy: false, modsBusy: false,
    setupBusy: undefined, updateInstalling: false, boot: { platform: {} },
    config: { activeProfile: profile, paths: { dataDir: 'data' } }, values: { frame_rate: '30' },
    settingsQueue: Promise.resolve(), document: { activeElement: { id: 'apply-ps5-pro-preset' }, body: {} },
    icons: { spark: '*', revert: '<' }, t: (text, ...args) => text.replace(/\{(\d+)\}/g, (_, i) => args[i]),
    tx: (text, ...args) => app.t(text, ...args), isNvidiaGpu: () => nvidia,
    el: () => undefined,
    flushPendingWrites: async () => { calls.push(['flush', app.editingProfile, app.ps5ProBlocked()]) },
    forkDefaultProfile() { calls.push('fork'); app.config.activeProfile = 'Profile 1' },
    saveConfig: async () => { calls.push(['config', app.config.activeProfile]) },
    clearTrimUndo() { calls.push('clear') },
    refreshSettingsBackup: async () => { calls.push('backup') },
    refreshProfileControls() {}, updateChrome() { app.chrome = app.ps5ProBlocked() },
    refreshSettingsViewPreservingFocus() { app.html = app.renderPs5ProPreset() }, syncSettingsCounts() {},
    setNotice(message, error) { app.notice = { message, error: !!error } },
    async invoke(command, args) {
      calls.push([command, args])
      if (app.fail) throw new Error('disk full')
      return command === 'apply_ps5_pro_preset' ? { upscaler: args.nvidia ? 'dlss' : 'fsr' } : { frame_rate: '30' }
    },
  }
  runInNewContext(script, app)
  return app
}

test('the callout names vendor-safe upscaling, high VRAM and offers Restore only with a backup', () => {
  const nvidia = fixture().renderPs5ProPreset()
  assert.match(nvidia, /DLSS Quality, Ray Reconstruction and Reflex Boost, frame generation off/)
  assert.match(nvidia, /Heavy VRAM/)
  assert.match(nvidia, /12 GB of VRAM/)
  assert.doesNotMatch(nvidia, /restore-settings-backup/)
  const amd = fixture({ nvidia: false, backup: true }).renderPs5ProPreset()
  assert.match(amd, /FSR Quality, frame generation off/)
  assert.doesNotMatch(amd, /DLSS|Reflex|Ray Reconstruction/)
  assert.match(amd, /data-action="restore-settings-backup"/)
  const pending = fixture()
  pending.hardwarePending = true
  assert.equal(pending.renderPs5ProPreset(), '')
  const loading = fixture()
  loading.settingsLoaded = false
  assert.match(loading.renderPs5ProPreset(), /data-action="apply-ps5-pro-preset" disabled/)
})

test('applying runs as a profile edit, forks Default, passes profile and vendor, then unlocks', async () => {
  for (const nvidia of [true, false]) {
    const app = fixture({ nvidia, profile: 'Default' })
    await app.replaceSettings('apply_ps5_pro_preset')
    assert.deepEqual(plain(app.calls), [
      ['flush', true, true], 'fork', ['config', 'Profile 1'],
      ['apply_ps5_pro_preset', { dataDir: 'data', profile: 'Profile 1', nvidia }], 'clear', 'backup',
    ])
    assert.deepEqual(plain(app.values), { upscaler: nvidia ? 'dlss' : 'fsr' })
    assert.equal(app.settingsRequest, 4)
    assert.equal(app.settingsBackup, true)
    assert.equal(app.editingProfile, false)
    assert.equal(app.chrome, false)
    assert.equal(app.notice.error, false)
    assert.match(app.html, /restore-settings-backup/)
    assert.doesNotMatch(app.html, / disabled/)
  }
})

test('a failed apply after forking Default returns to Default and keeps the values', async () => {
  const app = fixture({ profile: 'Default' })
  app.fail = true
  await app.replaceSettings('apply_ps5_pro_preset')
  assert.equal(app.config.activeProfile, 'Default')
  assert.deepEqual(plain(app.calls.filter(call => call[0] === 'config')), [['config', 'Profile 1'], ['config', 'Default']])
  assert.deepEqual(plain(app.values), { frame_rate: '30' })
  assert.deepEqual(plain(app.notice), { message: 'Could not apply the PS5 Pro preset.', error: true })
  assert.equal(app.editingProfile, false)
  // A named profile is never switched away on failure.
  const named = fixture()
  named.fail = true
  await named.replaceSettings('apply_ps5_pro_preset')
  assert.equal(named.config.activeProfile, 'Mine')
  assert.ok(!named.calls.some(call => call[0] === 'config'))
})

test('restore names the profile; blocked or pending-path states change nothing', async () => {
  const app = fixture({ backup: true })
  app.values = { upscaler: 'dlss' }
  await app.replaceSettings('restore_settings_backup')
  assert.deepEqual(plain(app.calls), [['flush', true, true], ['restore_settings_backup', { dataDir: 'data', profile: 'Mine' }], 'clear', 'backup'])
  assert.deepEqual(plain(app.values), { frame_rate: '30' })
  assert.equal(app.settingsBackup, false)
  assert.equal(app.config.activeProfile, 'Mine')

  for (const block of [{ starting: true }, { editingProfile: true }, { updateInstalling: true }, { boot: { platform: { importPath: 'x' } } }]) {
    const blocked = fixture()
    Object.assign(blocked, block)
    await blocked.replaceSettings('apply_ps5_pro_preset')
    assert.deepEqual(plain(blocked.calls), [], JSON.stringify(block))
  }
  const paths = fixture()
  paths.pendingPaths = new Set([Promise.resolve(false)])
  await paths.replaceSettings('apply_ps5_pro_preset')
  assert.deepEqual(plain(paths.calls), ['backup'])
  assert.equal(paths.editingProfile, false)
})

test('updateChrome keeps the preset buttons in step with the shared guard', () => {
  const shell = modules.find(file => file.fileName === 'shell.ts')
  const chrome = shell.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'updateChrome').getText()
  assert.match(chrome, /querySelectorAll<HTMLButtonElement>\('\.ps5-pro-preset button'\)\) btn\.disabled = ps5ProBlocked\(\)/)
  const app = fixture()
  assert.equal(app.ps5ProBlocked(), false)
  app.editingProfile = true
  assert.equal(app.ps5ProBlocked(), true)
  app.editingProfile = false
  app.process = { active: true }
  assert.equal(app.ps5ProBlocked(), true)
})
