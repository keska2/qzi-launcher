'use strict'
// Performance page, rendering, motion, storage, renderer presets and the changelog.

// ── Measurements ───────────────────────────────────────────────────────────

/** Samples of the last minutes. They exist only while something measures: this page or the optional recording. */
const PERF = { list: [], users: 0, timer: 0, fps: null, frame: null }
let frameWatch = 0
/** Counts real animation frames of this window for one second. */
const measureFrames = () => new Promise(done => {
  let n = 0, first = 0, last = 0, worst = 0
  const my = ++frameWatch, limit = setTimeout(() => { if (my === frameWatch) frameWatch++; done(null) }, 2500)
  const tick = t => {
    if (my !== frameWatch) return
    if (first) worst = Math.max(worst, t - last)
    else first = t
    last = t
    if (t - first < 900) { n++; return requestAnimationFrame(tick) }
    clearTimeout(limit)
    done({ fps: n / (t - first) * 1000, frame: (t - first) / n, worst })
  }
  requestAnimationFrame(tick)
})
const taskSpeed = () => [...S.tasks.values()].filter(t => t.state === 'running').reduce((a, t) => a + (t.speed || 0), 0)
async function samplePerf() {
  clearTimeout(PERF.timer)
  const watching = PERF.users > 0 && !document.hidden
  if (!watching && !S.settings.perfRecord) { rpc('perf.stop').catch(() => {}); return }
  const [v, f] = await Promise.all([rpc('perf').catch(() => null), watching ? measureFrames() : null])
  if (v) {
    const s = { ...v, at: Date.now(), fps: f?.fps, frame: f?.frame, worst: f?.worst, down: taskSpeed() }
    PERF.list.push(s)
    if (PERF.list.length > 1800) PERF.list.splice(0, 300)
    fire('perf', s)
  }
  PERF.timer = setTimeout(samplePerf, watching ? 100 : 5000)
}
/** Measures while the current page is open. */
function watchPerf(f) {
  PERF.users++
  on('perf', f)
  leaving.push(() => { PERF.users-- })
  samplePerf()
}
document.addEventListener('visibilitychange', () => { if (!document.hidden && PERF.users > 0) samplePerf() })

const percent = v => v == null ? '–' : `${v < 10 ? v.toFixed(1) : Math.round(v)}%`
pages.performance = () => {
  const total = { ram: 0, vram: 0 }, hz = v => v == null ? '–' : String(Math.round(v))
  const TILES = [
    ['CPU', s => s.cpu, percent, s => `Launcher ${percent(s.launcher.cpu)}`, 100],
    ['Memory', s => s.ram, size, s => `of ${size(s.ramTotal)}`, s => s.ramTotal],
    ['GPU', s => s.gpu, percent, s => `Launcher ${percent(s.launcher.gpu)}`, 100],
    ['Video memory', s => s.vram, size, () => total.vram ? `of ${size(total.vram)}` : 'All programs', () => total.vram || 0],
    ['Launcher FPS', s => s.fps, hz, s => s.frame ? `Frame time ${s.frame.toFixed(1)} ms, longest ${s.worst.toFixed(1)} ms` : '', 0],
    ['Launcher memory', s => s.launcher.ram, size, () => 'Private memory with its web view', 0],
    ['Minecraft', s => s.game?.ram, v => v == null ? 'Not running' : size(v), s => s.game ? `CPU ${percent(s.game.cpu)}, GPU ${percent(s.game.gpu)}` : 'Shown while a profile from this launcher runs', 0],
    ['Download speed', s => s.down, v => `${size(v || 0)}/s`, () => `${plural([...S.tasks.values()].filter(active).length, 'task')} in progress`, 0],
    ['Storage', s => s.diskTotal - s.diskFree, size, s => `${size(s.diskFree)} free of ${size(s.diskTotal)}`, s => s.diskTotal]
  ]
  let span = 60
  const recent = () => { const from = Date.now() - span * 1000, l = PERF.list.filter(s => s.at > from), step = Math.ceil(l.length / 60); return l.filter((_, i) => (l.length - 1 - i) % step === 0) }
  const tiles = TILES.map(([name, get, show, note, max]) => {
    const value = h('b', '–'), small = h('small')
    let g = graph(typeof max === 'number' ? max : 0)
    const e = h('section.tile', h('small', name), value, small, g)
    return { e, put(s, first) {
      const top = typeof max === 'function' ? max(s) : max
      if (first || span > 60) { const n = graph(top); g.replaceWith(n); g = n; g.load(recent().map(x => get(x) || 0)) } else g.push(get(s))
      value.textContent = show(get(s))
      small.textContent = note(s)
      e.classList.toggle('off', get(s) == null)
    } }
  })
  let first = true, skipped = 0
  const put = s => {
    // Long ranges change slowly, so they are drawn less often.
    if (!first && span > 60 && ++skipped % 5) return
    tiles.forEach(t => t.put(s, first))
    first = false
  }
  const backend = later(() => rpc('render.info'), r => {
    total.vram = r.vram
    return [h('div.head', h('div', h('h2', backendName(r)), h('p.dim', `${r.gpu || 'Unknown graphics card'}${r.driver ? `, driver ${r.driver}` : ''}`)), btn('Rendering settings', () => go('settings', 'rendering'), 'gear'))]
  }, loading(1))
  if (PERF.list.length) requestAnimationFrame(() => put(PERF.list[PERF.list.length - 1]))
  watchPerf(put)
  return [head('Performance', segmented([['60', '1 min'], ['300', '5 min'], ['1800', '30 min']], '60', v => { span = +v; first = true; if (PERF.list.length) put(PERF.list[PERF.list.length - 1]) }, 'Range')), h('section.card', backend), h('div.tiles.stagger', tiles.map(t => t.e)),
    h('section.card', row('Record in the background', 'Takes a sample every five seconds, also on other pages. Without it, measuring stops when you leave this page.', toggle(S.settings.perfRecord, v => { set({ perfRecord: v }); samplePerf() }, 'Record in the background')))]
}

// ── Rendering of the launcher ──────────────────────────────────────────────

const BACKENDS = { vulkan: 'Vulkan', d3d11: 'Direct3D 11', opengl: 'OpenGL', software: 'Software rendering' }
const backendName = r => BACKENDS[r.backend] || 'Not known yet'
/** Asks the running interface which driver really draws it. */
function realRenderer() {
  try {
    const gl = document.createElement('canvas').getContext('webgl'), x = gl?.getExtension('WEBGL_debug_renderer_info')
    const name = gl ? String(gl.getParameter(x ? x.UNMASKED_RENDERER_WEBGL : gl.RENDERER)) : ''
    gl?.getExtension('WEBGL_lose_context')?.loseContext()
    return name
  } catch { return '' }
}
async function reportRenderer() {
  const r = await rpc('render.ok', { renderer: realRenderer() }).catch(() => null)
  if (r?.note) toast(r.note, 'info', { label: 'Details', run: () => go('settings', 'rendering') })
  document.documentElement.classList.toggle('safe', !!r?.safe)
  if (r?.safe) { S.safe = true; toast('Safe Mode: software rendering, no animations.', 'info', { label: 'Leave', run: () => win('restart') }); applyTheme() }
}
function renderingSettings() {
  const s = S.settings, live = h('b', '–'), time = h('b', '–')
  watchPerf(x => { if (x.fps) { live.textContent = `${Math.round(x.fps)} FPS`; time.textContent = `${x.frame.toFixed(1)} ms` } })
  const restart = h('div')
  const details = later(() => rpc('render.info'), r => {
    fill(restart, r.restart && h('div.issue.warn', ico('refresh', 18), h('p', 'The new rendering settings are used after a restart.'), btn('Restart now', () => win('restart'), null, 'small primary')))
    const g = r.vulkan?.gpus?.find(x => x.type !== 'Software')
    return [h('dl.facts', [['Active backend', r.backend ? `${BACKENDS[r.backend]}${r.safe ? ' (Safe Mode)' : ''}` : 'Not known yet'], ['Reported by the driver', r.renderer], ['Graphics card', r.gpu], ['Driver', g?.driver ? `${g.driver} (Windows ${r.driver})` : r.driver], ['Vulkan', g ? `${g.api} on ${g.name}, loader ${r.vulkan.loader}` : 'No Vulkan graphics card found'], ['Graphics memory', r.vram ? size(r.vram) : ''], ['Did not work', r.failed.map(f => BACKENDS[f]).join(', ')]].filter(x => x[1]).map(([k, v]) => [h('dt', k), h('dd.selectable', v)]), h('dt', 'Interface'), h('dd', live, ' with a frame time of ', time)),
      h('div.acts', btn('Check the graphics driver again', async () => { await call('render.retry'); details.reload() }, 'refresh'))]
  }, loading(4))
  const changed = patch => { set(patch); setTimeout(details.reload, 450) }
  return [restart, h('section.card', h('h2', 'Launcher window'), details),
    h('section.card', h('h2', 'Backend'), row('Preferred backend', 'Automatic uses Direct3D 11, which Windows shows with the least work. If a backend does not start, the next one is used.', select([['auto', 'Automatic (Direct3D 11 first)'], ['vulkan', 'Vulkan'], ['d3d11', 'Direct3D 11'], ['software', 'Software rendering']], s.renderer, v => changed({ renderer: v }), 'Preferred backend')),
      h('p.dim', 'OpenGL is not offered: the Windows web view answers it with software rendering. The backend draws this window only. Minecraft has its own renderer setting in each profile at the top of its page.')),
    h('section.card', h('h2', 'Frames'), row('Maximum interface FPS', 'Automatic follows your monitor, up to 240 Hz and more', select([['0', 'Automatic'], ...[30, 60, 90, 120, 144, 165, 240].map(n => [String(n), `${n} FPS`])], String(s.maxFps), v => set({ maxFps: +v }), 'Maximum interface FPS')),
      row('VSync', 'Without it, animations may tear and use more power', toggle(s.vsync, v => changed({ vsync: v }), 'VSync'))),
    h('section.card', h('h2', 'Something looks wrong?'), row('Safe Mode', 'Restarts the launcher once with software rendering and without animations', btn('Restart in Safe Mode', () => win('restart.safe'), 'shield')))]
}

// ── Appearance ─────────────────────────────────────────────────────────────

const ACCENTS = ['#f5f5f5', '#c9c9c9', '#9a9a9a', '#8fa3b8', '#93ab9b', '#b8a58f', '#ab95a8', '#b58f8f']
function appearanceSettings() {
  const s = S.settings, t = (k, title, text) => row(title, text, toggle(s[k], v => set({ [k]: v }), title))
  const paper = async path => { const r = await call('wallpaper', { path }); if (r) { S.settings = { ...S.settings, wallpaper: r.wallpaper }; applyTheme(); refresh() } }
  const demo = h('div.seg', { 'aria-hidden': 'true', style: { width: '210px', height: '34px' } }, h('i', { style: { width: '66px' } }))
  let to = 0
  const play = () => { to = to ? 0 : 136; demo.firstChild.style.transform = `translateX(${to}px)` }
  return [h('section.card', h('h2', 'Theme'), row('Colors', '', segmented([['dark', 'Black'], ['light', 'Light'], ['system', 'Same as Windows']], s.theme, v => set({ theme: v }), 'Theme')),
    row('Accent', 'White is the default', h('div.swatches', ACCENTS.map(c => h('button', { style: { '--c': c }, 'aria-label': `Accent ${c}`, 'aria-pressed': String(c === s.accent), onclick: () => { set({ accent: c }); refresh() } })), h('input', { type: 'color', value: s.accent, 'aria-label': 'Custom accent color', oninput: e => set({ accent: e.target.value }) })))),
  h('section.card', h('h2', 'Background'), row('Picture', 'PNG, JPG, WEBP or GIF up to 40 MB', h('div.acts', s.wallpaper && h('div.paper', { 'aria-hidden': 'true' }), btn('Choose', async () => { const [f] = await call('pick', { title: 'Choose a background', label: 'Images', ext: ['png', 'jpg', 'jpeg', 'webp', 'gif'] }) || []; if (f) paper(f) }, 'image'), s.wallpaper && btn('Remove', () => paper(''), 'x'))),
    s.wallpaper && row('Dim the picture', 'Keeps text readable', h('div.slider', h('input', { type: 'range', min: 20, max: 90, value: s.wallpaperDim, 'aria-label': 'Dim the picture', oninput: e => set({ wallpaperDim: +e.target.value }) }))),
    t('background', 'Moving light', 'Slow gradients behind the window. They pause when the launcher is not in front.')),
  h('section.card', h('h2', 'Motion'), t('animations', 'Animations', 'Turn off to make every change instant'), t('reducedMotion', 'Reduced motion', 'Replaces movement with short fades. The Windows setting is respected too.'),
    row('Animation speed', '', h('div.acts', demo, segmented([['0.5', 'Slow'], ['1', 'Normal'], ['1.5', 'Fast'], ['2.5', 'Very fast']], String(s.animSpeed), v => { set({ animSpeed: +v }); play() }, 'Animation speed')))),
  h('section.card', h('h2', 'Home'), row('Widgets', 'Choose what Home shows and in which order', btn('Customize', customizeHome, 'edit')))]
}

// ── Storage ────────────────────────────────────────────────────────────────

function storageSettings() {
  const used = later(() => rpc('storage'), r => { const max = Math.max(...r.parts.map(x => x.size), ...r.profiles.map(x => x.size), 1), bar = x => h('div.meter', h('span', x.name), h('small', size(x.size)), h('i', { style: { '--v': x.size / max } })); return [h('div.figure', h('b', size([...r.parts, ...r.profiles].reduce((a, x) => a + x.size, 0))), h('small', 'in total')), r.parts.map(bar), r.profiles.length > 0 && h('h3', 'Profiles'), r.profiles.sort((a, b) => b.size - a.size).map(bar)] })
  const freed = (n, reload) => { if (n !== undefined) { toast(`${size(n)} freed.`, 'ok'); reload(); used.reload() } }
  const clean = later(() => rpc('unused'), u => {
    const line = (k, title, text) => row(title, u[k].count ? `${text} ${u[k].names.join(', ')}${u[k].count > u[k].names.length ? ` and ${u[k].count - u[k].names.length} more` : ''}` : 'Nothing to clean up', u[k].count ? btn(`Free ${size(u[k].size)}`, async () => { if (await ask(`Delete ${plural(u[k].count, 'item')}?`, k === 'versions' ? 'These game versions are not used by any profile. They are downloaded again when you need them.' : 'Log files and crash reports older than two weeks are deleted.', 'Delete', 'danger')) freed(await call('unused.remove', { kind: k }), clean.reload) }, 'trash') : ico('check'))
    return [line('versions', 'Unused game versions', 'No profile uses'), line('logs', 'Old logs', 'Older than two weeks:'),
      row('Download cache', 'Copies of downloaded files and search results', btn('Clear', async () => { if (await ask('Clear the download cache?', 'Only copies of downloaded files and search results are deleted. Profiles are not affected.', 'Clear')) freed(await call('cache.clear'), () => {}) }, 'trash'))]
  }, loading(2))
  const twins = h('div'), look = () => fill(twins, later(() => rpc('duplicates'), d => d.groups.length ? [h('div.issue.warn', ico('copy', 18), h('p', `${plural(d.groups.length, 'file')} exist more than once and use ${size(d.wasted)} extra.`), btn('Store them once', async () => {
    if (await ask('Store equal files only once?', 'Every profile keeps its file and works as before. The files were compared by checksum and are joined with hard links, which Windows supports on NTFS drives. Removing a mod from one profile does not affect the others.', 'Store once')) freed(await call('duplicates.share'), look)
  }, null, 'small primary')), h('div.lines', d.groups.slice(0, 60).map(g => h('div.line', h('div', h('b', g.name), h('small', g.profiles.join(', '))), h('small', size(g.wasted)))))] : h('p.dim', 'No file is stored twice.'), loading(3)))
  return [h('section.card', h('h2', 'Used space'), used), h('section.card', h('h2', 'Clean up'), clean),
    h('section.card', h('div.head', h('div', h('h2', 'Duplicate files'), h('p.dim', 'Compares mods, resource packs and shaders of all profiles. Game files are always shared.')), btn('Search', look, 'search')), twins),
    h('section.card', h('h2', 'Folders'), later(systemInfo, i => [row('QZI Launcher', `${i.programDir}. To move it, run the installer again and choose another folder.`, btn('Open', () => call('open.folder', { id: ':program' }), 'folder')), row('Minecraft', `${i.dataDir}. Profiles, worlds, mods and game files.`, h('div.acts', btn('Open', () => call('open.folder', {}), 'folder'), btn('Move', async () => { const [path] = await call('pick', { mode: 'folder', title: 'Choose where Minecraft lives' }) || []; if (path && await ask('Move Minecraft?', 'Everything is copied to the new folder. The old folder is kept until you delete it yourself. The launcher restarts afterwards.', 'Copy and switch')) call('data.move', { path }) })))], loading(2)))]
}
function backupSettings() {
  const s = S.settings
  return h('section.card', h('h2', 'Backups'), row('Back up mods before updates', 'Keeps the last five automatic backups per profile', toggle(s.autoBackup, v => set({ autoBackup: v }), 'Back up mods before updates')),
    row('Back up worlds and settings', 'Runs in the background for profiles you played, never while a game or download is running', select([['0', 'Never'], ['1', 'Every day'], ['3', 'Every 3 days'], ['7', 'Every week'], ['30', 'Every month']], String(s.backupEvery), v => set({ backupEvery: +v }), 'Back up worlds and settings')),
    row('Automatic backups to keep', 'Per profile. Older ones are deleted, your own backups never.', select(['1', '3', '5', '10'], String(s.backupKeep), v => set({ backupKeep: +v }), 'Automatic backups to keep')))
}

// ── Renderer of Minecraft ──────────────────────────────────────────────────

/** The last known answer for each profile, so changing tabs does not make the switch flicker. */
const plans = new Map()
/** Lighter video settings for places with many players. No mods involved. */
function crowdSwitch(id) {
  const e = h('div.rend.job')
  let shown
  e.sync = () => {
    const p = profile(id), now = p && [p.crowd === true, !!running(id)].join()
    if (!p || now === shown) return
    shown = now
    const b = h('button', { 'aria-pressed': String(p.crowd === true), disabled: !!running(id), title: 'Render distance 10, simulation distance 5, entity distance 50%, minimal particles, no entity shadows, clouds or biome blend. Lower values of yours stay. Switching off brings your settings back.', onclick: async () => {
      const on = p.crowd !== true, r = await call('crowd', { id, on })
      if (r) { Object.assign(p, r, { modCount: p.modCount }); toast(on ? 'Video settings are now light for many players.' : 'Your video settings are back.', 'ok'); shown = null; e.sync() }
    } }, p.crowd === true ? 'On' : 'Off')
    fill(e, h('small', 'Crowded servers'), h('div.seg', { role: 'group', 'aria-label': 'Crowded servers' }, b))
  }
  e.sync()
  return e
}
/** Sodium or Vulkan with one click, on top of every profile. */
function rendererSwitch(id) {
  const e = h('div.rend.job', { hidden: true }), key = `renderer:${id}`
  let shown, wanted
  const pick = (r, o) => {
    if (o.key === r.current || running(id)) return
    if (o.problems.length) return notAvailable(o)
    wanted = o.key
    if (o.disable.length) toast(`${o.disable.map(d => d.name).join(', ')} will be paused, because ${o.key === 'vulkan' ? 'VulkanMod draws the game instead' : 'only one renderer can be active'}. Switch back at any time.`, 'info')
    track([key], 'renderer.apply', { id, choice: o.key })
  }
  e.sync = () => {
    const r = plans.get(id), gl = r?.options.find(o => o.key === 'opengl'), vk = r?.options.find(o => o.key === 'vulkan')
    e.hidden = !r || gl.problems.length > 0 && vk.problems.length > 0
    if (e.hidden) return
    const t = jobOf(key), busy = t && active(t) ? t : null, mod = cap(gl.renderer || ''), off = !!busy || !!running(id)
    const at = busy ? wanted : r.current, names = r.native ? [mod ? `${mod} + OpenGL` : 'OpenGL', vk.renderer ? `${mod} + Vulkan` : 'Vulkan'] : [mod || 'OpenGL', 'Vulkan']
    const note = busy ? (busy.total ? jobText(busy) : 'Switching') : running(id) ? 'Close the game to change it' : r.failed ? 'Vulkan crashed, so OpenGL is active again' : ''
    const now = JSON.stringify([at, names, note, off, gl.problems, vk.problems, gl.install, vk.install, r.current])
    if (now === shown) return
    shown = now
    fill(e, h('small', 'Renderer'), h('div.seg', { role: 'group', 'aria-label': 'Renderer' }, [gl, vk].map((o, i) => h('button' + (o.problems.length ? '.no' : ''), { 'aria-pressed': String(o.key === at), disabled: off, title: o.problems[0] || o.notes.join(' '), onclick: () => pick(r, o) }, names[i]))), note && h('small', note))
  }
  const load = () => rpc('renderer.plan', { id }).then(r => { plans.set(id, r); e.sync() }, () => {})
  e.sync()
  load()
  on('task.end', t => { if (t.profile === id) load() })
  on('mods.changed', load)
  return e
}
const notAvailable = o => modal(`${o.title} is not available`, h('div.report', o.problems.map(p => h('p.lv-bad', ico('x', 17), h('span', p)))), [{ label: 'Close', kind: 'primary' }])

/** Part of QZI Boost: choose how a profile renders. */
function rendererCard(id) {
  const box = later(() => rpc('renderer.plan', { id }), r => {
    const TEXT = { default: 'Mojang\'s own renderer without extra mods', opengl: 'Sodium or Embeddium, the usual choice', vulkan: r.native ? 'Minecraft\'s own Vulkan renderer, with Sodium if it exists' : 'VulkanMod draws the game instead of Sodium', custom: 'Choose rendering mods yourself' }
    const choose = o => {
      if (o.problems.length) return notAvailable(o)
      modal(`Use ${o.title}?`, h('div.form.report',
        h('p.lv-info', ico('save', 17), h('span', 'Mods and settings are backed up first.')),
        o.install.map(x => h('p.lv-ok', ico('down', 17), h('span', `${x} will be installed.`))),
        o.disable.length > 0 && h('p.lv-warn', ico('pause', 17), h('span', `${o.disable.map(d => d.name).join(', ')} will be disabled, not deleted. They come back when you switch again.`)),
        o.notes.map(n => h('p.lv-info', ico('info', 17), h('span', n))),
        o.key === 'vulkan' && h('p.lv-info', ico('shield', 17), h('span', 'If the first start crashes, the profile returns to OpenGL by itself.'))), [{ label: 'Cancel' }, { label: `Use ${o.title}`, kind: 'primary', run: () => track([`renderer:${id}`], 'renderer.apply', { id, choice: o.key }).then(x => x !== undefined) }])
    }
    return [h('div.head', h('div', h('h2', 'Renderer'), h('p.dim', `${r.gpu?.name || 'No Vulkan graphics card'}${r.gpu?.api ? ` · Vulkan ${r.gpu.api} · driver ${r.gpu.driver}` : ''}`)), r.current === 'vulkan' && btn('Return to OpenGL', () => call('renderer.revert', { id }).then(x => { if (x !== undefined) { toast('This profile uses OpenGL again.', 'ok'); box.reload(); fire('mods.changed') } }), 'back')),
      r.failed && h('div.issue.warn', ico('warn', 18), h('p', 'Vulkan crashed in this profile, so it was switched back to OpenGL.')),
      h('div.presets', r.options.map(o => h('button.preset' + (o.problems.length ? '.no' : ''), { 'aria-pressed': String(o.key === r.current), onclick: () => o.key !== r.current && choose(o) }, h('b', o.title), h('small', TEXT[o.key]), o.key === r.current ? h('em', o.key === 'vulkan' && r.verified === false ? 'Active, not tested yet' : 'Active') : o.problems.length > 0 && h('em', 'Not available'))))]
  }, loading(2))
  on('task.end', t => { if (t.profile === id) box.reload() })
  return h('section.card', box)
}

// ── Changelog ──────────────────────────────────────────────────────────────

pages.changelog = () => [head("What's new", iconBtn('back', 'Back', goBack, 'large')), later(() => rpc('changelog'), t => {
  const parts = t.split(/^# /m).filter(x => x.trim())
  return h('div.versiontabs.stagger', parts.map(x => h('section.card', rich('# ' + x))))
})]
