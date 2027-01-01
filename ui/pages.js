'use strict'
// All pages, the window frame, search palette and start-up.

// ── Shared pieces ──────────────────────────────────────────────────────────

const running = id => S.running.find(r => r.id === id)
const taskOf = id => [...S.tasks.values()].find(t => t.profile === id && active(t))
const pct = t => t.total ? Math.min(100, t.bytes / t.total * 100) : t.fileTotal ? t.files / t.fileTotal * 100 : 0
const version = p => p.loader === 'vanilla' ? p.mc : `${LOADERS[p.loader]} ${p.mc}`
const modText = p => p.loader === 'vanilla' ? '' : plural(p.modCount, 'mod')
const favorite = p => call('profile.edit', { id: p.id, patch: { favorite: !p.favorite } })
const reloadProfiles = debounce(async () => { S.profiles = await call('profiles') || S.profiles; fire('profiles.new') }, 120)

// A button that starts a download shows the progress itself. The value is the task, or 0 until the backend has answered.
const jobs = new Map(), STARTING = { state: 'running', total: 0, fileTotal: 0 }
const jobOf = key => { const id = jobs.get(key); return id === 0 ? STARTING : S.tasks.get(id) }
const jobText = t => t.state === 'queued' ? 'Waiting' : t.state === 'paused' ? 'Paused' : t.total ? `Downloading ${Math.floor(pct(t))}%` : 'Downloading'
/** Everything with the class `job` has a `sync` function. One pass per frame, however many tasks report. */
const syncJobs = (() => { let q = 0; return () => { q ||= requestAnimationFrame(() => { q = 0; document.querySelectorAll('.job').forEach(e => e.sync()) }) } })()
on('tasks', syncJobs, true); on('profiles.new', syncJobs, true); on('running.new', syncJobs, true)
/** Starts a task and connects it with the buttons that use one of these keys. */
async function track(keys, cmd, args) {
  const put = v => { keys.forEach(k => v === undefined ? jobs.delete(k) : jobs.set(k, v)); syncJobs() }
  put(0)
  const id = await call(cmd, args)
  put(typeof id === 'number' ? id : undefined)
  return id
}
/** Options: icon, cls, doneText (empty: the button can be used again), has() for things that are already there. */
function jobBtn(key, label, run, { icon = 'down', cls = 'primary', doneText = 'Installed', has } = {}) {
  const b = h('button.job'), busy = () => { const t = jobOf(key); return t && active(t) ? t : null }
  let shown
  b.sync = () => {
    const t = busy(), ok = !t && doneText && (jobOf(key)?.state === 'done' || has?.()), text = t ? jobText(t) : ok ? doneText : label
    b.style.setProperty('--p', t ? pct(t) + '%' : '0%')
    if (shown === text) return
    shown = text
    b.className = `btn job ${t ? 'busy' : ok ? '' : cls}`
    fill(b, ico(ok ? 'check' : t ? 'down' : icon, 18), h('span', text))
  }
  b.onclick = e => { e.stopPropagation(); busy() ? go('downloads') : run(e) }
  b.sync()
  return b
}

async function launch(p, server, safe) {
  if (!S.accounts.active) {
    const v = await new Promise(ok => {
      let v = ''
      modal('Sign in to play', h('p', 'Minecraft needs a Microsoft account that owns the game.' + (S.modrinth ? ' You can also send a copy of this profile to your Modrinth App and play there. Worlds are not copied.' : '')),
        [S.modrinth && { label: 'Play in Modrinth App', run: () => { v = 'modrinth' } }, { label: 'Sign in', kind: 'primary', run: () => { v = 'login' } }].filter(Boolean), { onclose: () => ok(v) })
    })
    if (v === 'modrinth') return toModrinth(p)
    if (v !== 'login') return
    go('accounts')
    return login()
  }
  await call('launch', { id: p.id, server, safe })
}

const toModrinth = async p => { if (await call('to.modrinth', { id: p.id })) toast(`${p.name} opens in Modrinth App in a moment. Confirm the import there and press Play.`, 'ok') }

function playBtn(id, big) {
  const b = h('button.play' + (big ? '.big' : ''))
  let shown
  const draw = () => {
    const p = profile(id)
    if (!p) return
    const t = taskOf(id), r = running(id), text = t ? (t.state === 'queued' ? 'Waiting' : t.held ? 'Paused' : t.total ? (big ? 'Downloading ' : '') + Math.floor(pct(t)) + '%' : big ? t.step || 'Preparing' : 'Starting') : r ? 'Stop' : 'Play'
    b.style.setProperty('--p', t ? pct(t) + '%' : '0%')
    // Tasks report four times a second; the button is built again only when it changes.
    const key = [text, !!t, !!r, p.name].join('|')
    if (key === shown) return
    shown = key
    b.className = 'play' + (big ? ' big' : '') + (t ? ' busy' : '') + (r ? ' on' : '')
    fill(b, t ? null : ico(r ? 'stop' : 'play', big ? 24 : 18), h('span', text))
    b.setAttribute('aria-label', `${t ? 'Preparing' : r ? 'Stop' : 'Play'} ${p.name}`)
  }
  b.onclick = async e => {
    e.stopPropagation()
    const p = profile(id)
    if (taskOf(id)) return go('downloads')
    if (!running(id)) return launch(p)
    if (await ask('Stop Minecraft?', `${p.name} will be closed immediately. Progress since the last save is lost.`, 'Stop the game', 'danger')) call('stop', { id })
  }
  draw()
  on('tasks', draw); on('running.new', draw); on('profiles.new', draw)
  return b
}

const profileMenu = (p, anchor) => { anchor.preventDefault?.(); menu(anchor, [
  !running(p.id) && !taskOf(p.id) && { label: 'Play', icon: 'play', run: () => launch(p) },
  { label: 'Open', icon: 'library', run: () => go('profile', p.id, 'mods') },
  { label: 'Open folder', icon: 'folder', run: () => call('open.folder', { id: p.id }) },
  { label: p.favorite ? 'Remove from favorites' : 'Add to favorites', icon: 'star', run: () => favorite(p) },
  { label: 'Move to a collection', icon: 'layers', run: () => moveToCollection(p) },
  { label: 'Settings', icon: 'gear', run: () => go('profile', p.id, 'settings') },
  '-',
  !running(p.id) && { label: 'Start in Safe Mode', icon: 'shield', run: () => safeStart(p) },
  { label: 'Renderer', icon: 'cpu', run: () => go('profile', p.id, 'boost') },
  { label: 'Duplicate', icon: 'copy', run: () => call('profile.duplicate', { id: p.id }).then(r => r && toast(`${p.name} was duplicated.`, 'ok')) },
  S.modrinth && { label: 'Play in Modrinth App', icon: 'play', run: () => toModrinth(p) },
  { label: 'Export', icon: 'up', run: () => exportDialog(p) },
  { label: 'Back up', icon: 'save', run: () => call('backup.create', { id: p.id, what: 'profile' }) },
  { label: 'Repair files', icon: 'refresh', run: () => repair(p.id) },
  '-',
  { label: 'Delete', icon: 'trash', danger: true, run: () => deleteProfile(p) }
]) }
async function safeStart(p) {
  if (await ask(`Start ${p.name} in Safe Mode?`, 'Minecraft starts with the same version and loader, but without mods, resource packs, shaders and your worlds. It uses its own folder, so nothing in the profile can change. If this works, the problem is in a mod or a setting.', 'Start')) launch(p, undefined, true)
}
function moveToCollection(p) {
  const all = [...new Set([...S.settings.collections, ...S.profiles.map(x => x.collection)])].filter(Boolean).sort()
  const put = async collection => { m.close(); await call('profile.edit', { id: p.id, patch: { collection } }) }
  const m = modal(`Move ${p.name}`, h('div.lines', ['', ...all].map(g => h('button.line', { onclick: () => put(g) }, ico(g ? 'layers' : 'x'), h('div', h('b', g || 'No collection')), g === p.collection && ico('check', 17))), h('button.line', { onclick: async () => { m.close(); const n = await prompt('New collection', '', 'Collection name', 'Create'); if (n) { if (!all.includes(n)) set({ collections: [...S.settings.collections, n] }); put(n) } } }, ico('plus'), h('div', h('b', 'New collection')))))
}
async function repair(id, libraries) {
  if (await ask(libraries ? 'Reinstall libraries?' : 'Repair game files?', 'Every game file is checked. Damaged files are deleted and downloaded again. Mods, worlds and settings are not touched.', libraries ? 'Reinstall' : 'Repair')) call('profile.repair', { id, libraries: !!libraries })
}
async function deleteProfile(p) {
  if (!await ask(`Delete ${p.name}?`, 'This permanently deletes the profile with its worlds, mods, screenshots and settings. Backups you made are kept on disk.', 'Delete profile', 'danger')) return
  if (await call('profile.delete', { id: p.id }) !== undefined) { toast(`${p.name} was deleted.`, 'ok'); if (here[0] === 'profile') go('library') }
}
function exportDialog(p) {
  let format = 'mrpack', worlds = false
  modal(`Export ${p.name}`, h('div.form',
    row('Format', 'Modrinth packs open in most launchers. A QZI file is an exact copy.', segmented([['mrpack', 'Modrinth (.mrpack)'], ['qzi', 'QZI (.zip)']], format, v => { format = v }, 'Format')),
    row('Include worlds', 'Makes the file larger.', toggle(false, v => { worlds = v }, 'Include worlds'))
  ), [{ label: 'Cancel' }, { label: 'Export', kind: 'primary', run: async () => {
    const [path] = await call('pick', { mode: 'save', title: 'Export profile', label: 'Modpack', ext: [format === 'mrpack' ? 'mrpack' : 'zip'], name: `${p.name.replace(/[\\/:*?"<>|]/g, ' ')}.${format === 'mrpack' ? 'mrpack' : 'zip'}` }) || []
    if (!path) return false
    call('export', { id: p.id, path, format, worlds })
  } }])
}
async function importFile() {
  const [path] = await call('pick', { title: 'Import a modpack', label: 'Modpacks', ext: ['mrpack', 'zip'] }) || []
  if (path) importPath(path)
}
async function importFolder() {
  const [path] = await call('pick', { mode: 'folder', title: 'Choose a game folder' }) || []
  if (path) importPath(path)
}
async function importPath(path) {
  const r = await call('import', { path })
  if (r?.found) importFound(r.found)
}
function manualDialog(files, id) {
  modal('Some files need your help', h('div.form', h('p', 'The authors of these files allow downloads only on the CurseForge website. Download each file there, then drop it onto this profile or put it into the folder shown.'),
    h('div.lines', files.map(f => h('div.line', h('div', h('b', f.title), h('small', `${f.file} → ${f.folder}`)), btn('Open page', () => openUrl(f.url), 'link'))))), [id && { label: 'Open profile folder', run: () => { call('open.folder', { id }); return false } }, { label: 'Done', kind: 'primary' }].filter(Boolean), { wide: true })
}

// ── Version picker and new profile ─────────────────────────────────────────

let versionsCache
const gameVersions = async () => versionsCache ||= await rpc('versions')

function versionPicker(mc, loader, loaderVersion = '') {
  const value = { mc, loader, loaderVersion }
  const e = h('div.vp')
  let type = 'release', query = '', all = []
  const mcBox = h('div.versions', { role: 'listbox', 'aria-label': 'Minecraft version' }), lv = h('div.loaderv')
  const drawList = () => {
    const l = all.filter(v => (type === 'old' ? v.type.startsWith('old') : v.type === type) && v.id.includes(query)).slice(0, 400)
    fill(mcBox, l.length ? l.map(v => h('button', { role: 'option', 'aria-selected': String(v.id === value.mc), onclick: () => { value.mc = v.id; value.loaderVersion = ''; drawList(); drawLoader() } }, h('b', v.id), h('small', date(v.date)))) : h('p.dim', 'No version matches.'))
  }
  let turn = 0
  const drawLoader = async () => {
    const my = ++turn
    if (value.loader === 'vanilla' || !value.mc) return fill(lv)
    fill(lv, h('p.dim', 'Looking for loader versions…'))
    let l = []
    try { l = await rpc('loaders', { loader: value.loader, mc: value.mc }) } catch (x) { if (my === turn) fill(lv, h('p.bad', x.message)); return }
    if (my !== turn) return
    e.ok = l.length > 0
    if (!l.length) return fill(lv, h('p.bad', `${LOADERS[value.loader]} is not available for Minecraft ${value.mc}.`))
    fill(lv, h('label.field', `${LOADERS[value.loader]} version`, select([['', 'Recommended'], ...l.slice(0, 80).map(x => [x.version, x.version + (x.stable ? '' : ' (unstable)')])], value.loaderVersion, v => { value.loaderVersion = v }, 'Loader version')))
  }
  fill(e,
    h('div.field', 'Mod loader', segmented(Object.entries(LOADERS), loader, v => { value.loader = v; value.loaderVersion = ''; drawLoader(); fire('picker') }, 'Mod loader')),
    h('div.field', 'Minecraft version', h('div.bar', segmented([['release', 'Releases'], ['snapshot', 'Snapshots'], ['old', 'Legacy']], type, v => { type = v; drawList() }, 'Version type'), searchBox('', v => { query = v; drawList() }, 'Find a version'))), mcBox, lv)
  gameVersions().then(v => {
    all = v.versions
    value.mc ||= v.latest.release
    const cur = all.find(x => x.id === value.mc)
    if (cur && cur.type !== 'release') { type = cur.type.startsWith('old') ? 'old' : cur.type; e.querySelectorAll('.bar .seg button').forEach((b, i) => b.setAttribute('aria-pressed', String(['release', 'snapshot', 'old'][i] === type))) }
    drawList(); drawLoader()
    mcBox.querySelector('[aria-selected=true]')?.scrollIntoView({ block: 'center' })
  }, x => fill(mcBox, h('p.bad', x.message)))
  return Object.assign(e, { value, ok: true })
}
function newProfile() {
  const name = h('input', { placeholder: 'My profile', maxLength: 80, autofocus: true }), picker = versionPicker('', 'fabric')
  let boost = 'balanced'
  const boostRow = row('QZI Boost', 'Adds performance mods that support this version.', select([['', 'Off'], ['balanced', 'Balanced'], ['max', 'Maximum FPS'], ['quality', 'Visual quality'], ['lowend', 'Low-end PC']], boost, v => { boost = v }, 'QZI Boost'))
  on('picker', () => { boostRow.hidden = picker.value.loader === 'vanilla' })
  modal('New profile', h('div.form', h('label.field', 'Name', name), picker, boostRow), [{ label: 'Cancel' }, { label: 'Create', kind: 'primary', run: async () => {
    const v = picker.value
    if (!v.mc || (v.loader !== 'vanilla' && !picker.ok)) { toast('Choose a version that is available for this loader.', 'error'); return false }
    const p = await call('profile.create', { name: name.value.trim() || `${LOADERS[v.loader]} ${v.mc}`, ...v })
    if (!p) return false
    S.profiles.unshift(p)
    if (boost && v.loader !== 'vanilla') applyPreset(p.id, boost)
    go('profile', p.id, 'mods')
  } }], { wide: true })
}
async function applyPreset(id, preset) {
  const plan = await call('boost.plan', { id, preset })
  if (plan) track([`boost:${id}`], 'boost.apply', { id, preset, slugs: plan.items.filter(i => i.selected).map(i => i.slug), options: true })
}

// ── Home ───────────────────────────────────────────────────────────────────

const WIDGETS = { recent: 'Profiles', stats: 'Playtime', updates: 'Mod updates', downloads: 'Downloads', servers: 'Favorite servers', news: 'Minecraft news', announcements: 'Launcher announcements', system: 'System' }
let updateInfo
const updateCheck = () => updateInfo ||= rpc('update.check').catch(e => ({ error: e.message }))
const systemInfo = (() => { let v; return () => v ||= rpc('system') })()

pages.home = () => {
  const p = S.profiles.find(x => running(x.id)) || S.profiles[0]
  let known = S.profiles.map(x => x.id + x.name + x.banner + x.icon + x.favorite + x.modCount + (x.updates?.length || 0)).join()
  on('profiles.new', () => { const k = S.profiles.map(x => x.id + x.name + x.banner + x.icon + x.favorite + x.modCount + (x.updates?.length || 0)).join(); if (k !== known && !modalDepth) { known = k; refresh() } })
  if (!p) {
    return h('section.first', h('img', { src: '/icon.png', alt: '', width: 120 }), h('h1', 'Welcome to QZI Launcher'), h('p', 'Create a profile to start playing. Each profile keeps its own version, mods, worlds and settings.'),
      h('div.acts', btn('Create a profile', newProfile, 'plus', 'primary large'), btn('Import from another launcher', () => go('modpacks', 'import'), 'down', 'large'), S.accounts.configured && btn('Sign in', () => go('accounts'), 'user', 'large')))
  }
  const hero = h('section.hero', banner(p), h('div.heroin', h('div.who', profileIcon(p, 'pic.xl'), h('div', h('small', running(p.id) ? 'Playing now' : p.lastPlayed ? `Last played ${ago(p.lastPlayed)}` : 'Ready to play'), h('h1', p.name), h('p', [version(p), modText(p), p.playtime ? duration(p.playtime) + ' played' : ''].filter(Boolean).join('  ·  ')))),
    h('div.acts', playBtn(p.id, true), btn('Open profile', () => go('profile', p.id, 'mods'), null, 'large'), iconBtn('dots', 'More', e => profileMenu(p, e.currentTarget), 'large'))))
  const draw = {
    recent: () => {
      const l = [...S.profiles].filter(x => x !== p).sort((a, b) => b.favorite - a.favorite).slice(0, 6)
      return l.length ? h('div.quick', l.map(x => h('div.qp', { onclick: () => go('profile', x.id, 'mods') }, profileIcon(x), h('div', h('button.link', { onclick: e => { e.stopPropagation(); go('profile', x.id, 'mods') } }, x.name, x.favorite && ico('star', 13)), h('small', version(x))), playBtn(x.id)))) : h('p.dim', 'Your other profiles appear here.')
    },
    stats: () => {
      const total = S.profiles.reduce((a, x) => a + x.playtime, 0), top = [...S.profiles].filter(x => x.playtime).sort((a, b) => b.playtime - a.playtime).slice(0, 4)
      return [h('div.figure', h('b', duration(total)), h('small', `in ${plural(S.profiles.length, 'profile')}`)), top.map(x => h('div.meter', h('span', x.name), h('small', duration(x.playtime)), h('i', { style: { '--v': x.playtime / top[0].playtime } })))]
    },
    updates: () => {
      const l = S.profiles.filter(x => x.updates?.length)
      return [l.length ? h('div.lines', l.map(x => h('div.line', h('div', h('b', x.name), h('small', plural(x.updates.length, 'update'))), btn('View', () => go('profile', x.id, 'mods'))))) : h('p.dim', 'No known updates.'), h('div.acts', btn('Check all profiles', checkAll, 'refresh'))]
    },
    downloads: () => {
      const e = h('div'), d = () => { const l = [...S.tasks.values()].filter(active); fill(e, l.length ? l.map(t => h('div.meter', h('span', t.title), h('small', `${Math.floor(pct(t))}%`), h('i', { style: { '--v': pct(t) / 100 } }))) : h('p.dim', 'Nothing is downloading.')) }
      d(); on('tasks', d)
      return e
    },
    servers: () => later(() => rpc('servers'), l => { l = l.filter(s => s.favorite); return l.length ? h('div.lines', l.map(serverLine)) : h('p.dim', 'Mark a server as favorite to see it here.') }, loading(2)),
    news: () => later(() => rpc('news'), l => h('div.news', l.slice(0, 4).map(n => h('button', { onclick: () => openUrl(n.url) }, pic(n.image, 'shot', () => h('span.shot')), h('b', n.title), h('small', date(n.date))))), h('div.news', loading(4, 'skel.tall'))),
    announcements: () => later(updateCheck, u => {
      if (u.error) return h('p.dim', `Updates could not be checked. ${u.error}`)
      return [u.available && h('div.line', h('div', h('b', `Version ${u.version} is available`), h('small', u.notes || '')), jobBtn('launcher', 'Update', installUpdate, { doneText: '' })), (u.announcements || []).map(a => h('div.note', h('b', a.title), h('p', a.text), h('small', a.date ? date(a.date) : ''))), h('div.line', h('div', h('b', `QZI Launcher ${S.version}`), h('small', u.available ? '' : 'See what is included in this version.')), btn("What's new", changelog))]
    }, loading(2)),
    system: () => later(systemInfo, s => h('dl.facts', [['Processor', s.cpu], ['Graphics', s.gpu], ['Memory', `${Math.round(s.ram / 1024)} GB, ${(s.free / 1024).toFixed(1)} GB free`], ['System', s.os], ['Java', s.java.length ? [...new Set(s.java.map(j => +j.version.replace(/^1\./, '').split(/[._]/)[0]))].sort((a, b) => a - b).join(', ') : 'Installed automatically']].map(([k, v]) => [h('dt', k), h('dd', v)])), loading(3))
  }
  const list = S.settings.widgets.filter(w => draw[w])
  return [hero, h('div.widgets.stagger', list.map(w => h('section.card.w-' + w, h('h2', WIDGETS[w]), draw[w]()))), h('div.center', btn('Customize Home', customizeHome, 'edit', 'quiet'))]
}
async function checkAll(e) {
  const b = e.currentTarget
  b.disabled = true
  let n = 0
  for (const p of S.profiles.filter(p => p.loader !== 'vanilla' && p.modCount)) n += (await call('mods.updates', { id: p.id }))?.length || 0
  b.disabled = false
  toast(n ? `${plural(n, 'mod update')} available.` : 'All mods are up to date.', 'ok')
}
function customizeHome() {
  let l = [...S.settings.widgets]
  const box = h('div.lines')
  const draw = () => fill(box, [...l, ...Object.keys(WIDGETS).filter(w => !l.includes(w))].map(w => {
    const i = l.indexOf(w), move = d => { [l[i], l[i + d]] = [l[i + d], l[i]]; draw() }
    return h('div.line', toggle(i >= 0, v => { l = v ? [...l, w] : l.filter(x => x !== w); draw() }, WIDGETS[w]), h('div', h('b', WIDGETS[w])), i > 0 && iconBtn('up', 'Move up', () => move(-1)), i >= 0 && i < l.length - 1 && iconBtn('downs', 'Move down', () => move(1)))
  }))
  draw()
  modal('Customize Home', box, [{ label: 'Cancel' }, { label: 'Save', kind: 'primary', run: () => { set({ widgets: l }); refresh() } }])
}
const changelog = () => go('changelog')
async function installUpdate() {
  const u = await updateCheck()
  if (!u.available || jobOf('launcher') && active(jobOf('launcher'))) return
  if (!await ask(`Update to ${u.version}?`, 'The installer is downloaded and verified. Then the launcher closes, updates and opens again. Your profiles, worlds, mods and settings stay as they are.', 'Update')) return
  const line = h('p.job'), note = toast(`Downloading QZI Launcher ${u.version}. The launcher restarts by itself.`, 'info', null, true)
  line.sync = () => { const t = jobOf('launcher'); if (t && active(t)) line.textContent = `QZI Launcher ${u.version}: ${jobText(t)}. The launcher restarts by itself.`; else if (t) note.close() }
  note.e.querySelector('p').replaceWith(line)
  if (await track(['launcher'], 'update.install') === undefined) note.close()
}

// ── Servers and screenshots ────────────────────────────────

const head = (title, ...right) => h('div.head', h('h1', title), h('div.acts', right))
const tabPlaces = new Map()
function tabBar(tabs, cur, change) {
  const line = h('i'), key = tabs.map(t => t[0]).join(), e = h('div.tabs', { role: 'tablist' }, tabs.map(([v, t, n]) => h('button', { role: 'tab', 'aria-selected': String(v === cur), onclick: () => change(v) }, t, n > 0 && h('em', num(n)))), line)
  const put = ([x, w]) => { line.style.width = w + 'px'; line.style.transform = `translateX(${x}px)` }
  const place = () => { const b = e.querySelector('[aria-selected=true]'); if (!b?.offsetWidth) return; const at = [b.offsetLeft + 12, b.offsetWidth - 24]; put(at); tabPlaces.set(key, at) }
  // The page is drawn again for another tab, so the line starts where it was.
  if (tabPlaces.has(key)) put(tabPlaces.get(key))
  requestAnimationFrame(() => requestAnimationFrame(place))
  new MutationObserver(place).observe(e, { attributes: true, subtree: true, attributeFilter: ['aria-selected'] })
  return e
}
// Servers
function motd(s) {
  const colors = { 0: '#7a7a7a', 1: '#5b6fd8', 2: '#3fae4e', 3: '#2fa7a7', 4: '#d0504a', 5: '#b25bc4', 6: '#e0a030', 7: 'inherit', 8: '#8a8f9c', 9: '#6f8cff', a: '#58c765', b: '#4cc6cf', c: '#f0706a', d: '#e383e8', e: '#d9b93c', f: 'inherit' }
  let color = 'inherit', bold = false
  return String(s || '').split(/§/).map((x, i) => {
    if (i) { const c = x[0]?.toLowerCase(); x = x.slice(1); if (colors[c]) { color = colors[c]; bold = false } else if (c === 'l') bold = true; else if (c === 'r') { color = 'inherit'; bold = false } }
    return x && h('span', { style: { color, 'font-weight': bold ? '700' : '400' } }, x)
  })
}
async function saveServer(s) { return call('server.save', s) }
function connect(s) {
  const preferred = profile(s.profile)
  if (preferred) return launch(preferred, s.address)
  if (!S.profiles.length) return toast('Create a profile first.', 'error')
  chooseProfile(`Join ${s.name} with`, S.profiles, p => launch(p, s.address))
}
/** A link from the website, opened by a button on Discord. Nothing starts before a profile is chosen. */
async function joinLink() {
  const j = await rpc('join')
  if (!j) return
  if (!S.profiles.length) return toast(`Create a profile${j.mc ? ` for Minecraft ${j.mc}` : ''} first, then join ${j.address}.`, 'error')
  const fits = p => p.mc === j.mc
  chooseProfile(`Join ${j.address}${j.mc ? ` (${j.mc})` : ''} with`, [...S.profiles.filter(fits), ...S.profiles.filter(p => !fits(p))], p => launch(p, j.address))
}
function serverLine(s, edit) {
  const info = h('div.state', h('small.dim', 'Checking…')), icon = h('span.sicon', ico('server', 24)), text = h('p.motd')
  const check = () => rpc('server.ping', { address: s.address }).then(r => {
    if (r.icon) fill(icon, h('img', { src: r.icon, alt: '' }))
    fill(text, motd(r.motd))
    fill(info, h('b', `${num(r.players)} / ${num(r.max)}`), h('small', [r.version?.slice(0, 28), r.ping != null && `${r.ping} ms`].filter(Boolean).join(' · ')))
    info.dataset.s = r.ping == null || r.ping > 250 ? 'slow' : 'good'
  }, e => { info.dataset.s = 'off'; fill(info, h('b', 'Offline'), h('small', e.message === 'Offline' ? 'No answer' : e.message)) })
  check()
  return h('div.server', icon, h('div', h('b', s.name), h('small', s.address), text), info,
    typeof edit === 'function' && [h('button.ib' + (s.favorite ? '.lit' : ''), { title: 'Favorite', 'aria-label': 'Favorite', onclick: () => saveServer({ ...s, favorite: !s.favorite }).then(edit) }, ico('star', 17)), iconBtn('dots', 'More', e => menu(e.currentTarget, [{ label: 'Check again', icon: 'refresh', run: check }, { label: 'Edit', icon: 'edit', run: () => editServer(s) }, { label: 'Copy address', icon: 'copy', run: () => copy(s.address) }, { label: 'Remove', icon: 'trash', danger: true, run: async () => { if (await ask(`Remove ${s.name}?`, 'The server is removed from this list only.', 'Remove', 'danger')) { await call('server.remove', { id: s.id }); refresh() } } }]))],
    btn('Join', () => connect(s), 'play', 'primary'))
}
const serversPage = () => later(() => rpc('servers'), l => l.length ? h('div.lines', l.sort((a, b) => b.favorite - a.favorite).map(s => serverLine(s, () => refresh()))) : empty('server', 'No servers yet', 'Add a server to see its status and join with one click.', btn('Add server', () => editServer(), 'plus', 'primary')))
function editServer(s = {}) {
  const name = h('input', { value: s.name || '', autofocus: true, maxLength: 60 }), address = h('input', { value: s.address || '', placeholder: 'play.example.com', spellcheck: false }), prof = select([['', 'Ask every time'], ...S.profiles.map(p => [p.id, `${p.name} (${version(p)})`])], s.profile || '')
  modal(s.id ? 'Edit server' : 'Add server', h('div.form', h('label.field', 'Name', name), h('label.field', 'Address', address), h('label.field', 'Join with profile', prof)), [{ label: 'Cancel' }, { label: 'Save', kind: 'primary', run: async () => {
    if (!await saveServer({ ...s, name: name.value, address: address.value, profile: prof.value })) return false
    refresh()
  } }])
}
function chooseProfile(title, list, pick) {
  const m = modal(title, h('div.lines', list.map(p => h('button.line', { onclick: () => { m.close(); pick(p) } }, profileIcon(p), h('div', h('b', p.name), h('small', version(p))), ico('next', 17)))))
}
const copy = t => navigator.clipboard.writeText(t).then(() => toast('Copied.', 'ok'), () => toast('Copying was not possible.', 'error'))

// Screenshots
function gallery(id) {
  return later(() => rpc('screenshots', { id }), l => {
    if (!l.length) return empty('image', 'No screenshots yet', 'Press F2 in the game to take one.')
    const url = s => `/screenshot/${s.profile}/${encodeURIComponent(s.file)}`
    const view = i => {
      const s = l[i]
      const m = modal(s.file, h('div.viewer', h('img', { src: url(s), alt: s.file }), h('small', `${s.profileName} · ${date(s.at)}`)), [{ label: 'Delete', icon: 'trash', run: async () => {
        if (!await ask('Delete this screenshot?', `${s.file} will be deleted permanently.`, 'Delete', 'danger')) return false
        await call('screenshot.delete', { id: s.profile, file: s.file }); refresh()
      } }, { label: 'Show in folder', icon: 'folder', run: () => { call('open.folder', { id: s.profile, sub: 'screenshots' }); return false } }, l.length > 1 && { label: 'Next', icon: 'next', kind: 'primary', run: () => { setTimeout(() => view((i + 1) % l.length)) } }].filter(Boolean), { wide: true })
      return m
    }
    return h('div.shots', l.map((s, i) => h('button', { onclick: () => view(i), title: s.file }, h('img', { src: url(s), alt: s.file, loading: 'lazy', decoding: 'async' }), h('small', id ? date(s.at) : s.profileName))))
  })
}

// ── Profile ────────────────────────────────────────────────────────────────

pages.profile = (id, tab = 'mods') => {
  const p = profile(id)
  if (!p) return empty('library', 'This profile no longer exists', '', btn('Go to Library', () => go('library')))
  const top = h('div.phead')
  let shown
  const drawTop = () => {
    const p = profile(id), key = p && JSON.stringify([p.name, p.mc, p.loader, p.icon, p.banner, p.modCount, p.playtime, p.collection])
    if (p && key !== shown) shown = key, fill(top, banner(p), iconBtn('back', 'Back', goBack, 'back'), h('div.in', profileIcon(p, 'pic.xl'), h('div', h('h1', p.name), h('p', [version(p), modText(p), duration(p.playtime) + ' played', p.collection].filter(Boolean).join('  ·  ')), h('div.rends', renderer, crowd)), h('div.acts', play, iconBtn('folder', 'Open folder', () => call('open.folder', { id }), 'large'), iconBtn('dots', 'More', e => profileMenu(p, e.currentTarget), 'large'))))
  }
  const play = playBtn(id, true), renderer = rendererSwitch(id), crowd = crowdSwitch(id)
  drawTop()
  on('profiles.new', () => { if (!profile(id)) return show(['library']); drawTop() })
  const tabs = [['mods', 'Mods', p.updates?.length], ['boost', 'QZI Boost'], ['resourcepack', 'Resource packs'], ['shader', 'Shaders'], ['worlds', 'Worlds'], ['gallery', 'Screenshots'], ['console', 'Console'], ['diagnostics', 'Diagnostics'], ['backups', 'Backups'], ['settings', 'Settings']]
  const body = { mods: modsTab, boost: boostTab, resourcepack: () => filesTab(id, 'resourcepack'), shader: () => filesTab(id, 'shader'), worlds: worldsTab, gallery, console: consoleTab, diagnostics: diagnosticsTab, backups: backupsTab, settings: settingsTab }[tab]
  return [top, tabBar(tabs, tab, t => { here = ['profile', id, t]; refresh() }), h('div.tab.t-' + tab, body(id))]
}

function modsTab(id) {
  const p = profile(id)
  if (p.loader === 'vanilla') return empty('packs', 'Vanilla does not load mods', 'Choose Fabric, Quilt, Forge or NeoForge in the profile settings to use mods.', btn('Profile settings', () => go('profile', id, 'settings'), 'gear', 'primary'))
  let data = { mods: [], issues: [] }, q = '', sort = 'name', filter = 'all', picked = new Set(), updates = p.updates || []
  const list = vlist(64, rowOf, 'fillh'), issues = h('div.issues'), bar = h('div.bar'), foot = h('small.dim')
  const files = () => [...picked]
  const act = async (cmd, args, ok) => { if (await call(cmd, { id, ...args }) !== undefined) { if (ok) toast(ok, 'ok'); picked.clear(); await load() } }
  const remove = async (f, name) => { if (await ask(f.length === 1 ? `Remove ${name || f[0]}?` : `Remove ${f.length} mods?`, 'The files are deleted from this profile.', 'Remove', 'danger')) act('mods.remove', { kind: 'mod', files: f }) }
  const upd = f => updates.find(u => u.file === f)
  const favs = () => S.settings.favoriteMods
  function rowOf(m) {
    const u = upd(m.file)
    return h('div.mod' + (m.enabled ? '' : '.off'), h('input', { type: 'checkbox', checked: picked.has(m.file), 'aria-label': `Select ${m.name}`, onchange: e => { e.target.checked ? picked.add(m.file) : picked.delete(m.file); drawBar() } }), contentIcon(m),
      h('div.nm', h('button.link', { onclick: () => modInfo(m) }, m.name), h('small', m.description || m.file)), h('div.ver', h('span', m.version || ''), h('small', m.source ? cap(m.source).replace('forge', 'Forge') : 'Local file')),
      u ? jobBtn(`update:${id}:${m.file}`, u.to.length > 16 ? 'Update' : `Update to ${u.to}`, () => track([`update:${id}:${m.file}`], 'mods.update', { id, files: [m.file] }), { icon: 'up', cls: 'small primary', doneText: '' }) : h('span'), toggle(m.enabled, v => act('mods.toggle', { files: [m.file], enabled: v }), `Enable ${m.name}`), iconBtn('dots', 'More', e => menu(e.currentTarget, [
        { label: 'Details', icon: 'info', run: () => modInfo(m) }, m.projectId && { label: 'Versions', icon: 'clock', run: () => go('project', m.source, m.projectId, 'versions', id) }, { label: 'Open configuration', icon: 'gear', run: () => call('mods.config', { id, modId: m.modId || '' }) },
        m.rollback && { label: `Return to ${m.rollback}`, icon: 'back', run: async () => { if (await ask(`Return to ${m.rollback}?`, `${m.name} is replaced by the version you had before. You can switch back the same way.`, 'Return')) act('mods.rollback', { file: m.file }, 'The older version is active again.') } },
        m.projectId && { label: favs().some(f => f.id === m.projectId) ? 'Remove from favorite mods' : 'Add to favorite mods', icon: 'heart', run: () => toggleSaved('favoriteMods', { source: m.source, id: m.projectId, title: m.name, icon: m.icon, kind: 'mod' }) }, '-', { label: 'Remove', icon: 'trash', danger: true, run: () => remove([m.file], m.name) }])))
  }
  function modInfo(m) {
    modal(m.name, h('div.form', m.description && h('p', m.description), h('dl.facts', [['Version', m.version], ['Authors', m.authors], ['Mod ID', m.modId], ['Loaders', (m.loaders || []).map(l => LOADERS[l] || l).join(', ')], ['File', m.file], ['Size', size(m.size)], ['Source', m.source ? cap(m.source) : 'Local file'], ['Added', m.added ? date(m.added) : ''], ['Installed as', m.auto ? 'Dependency' : 'Chosen by you']].filter(x => x[1]).map(([k, v]) => [h('dt', k), h('dd.selectable', v)]))), [m.projectId && { label: 'Open project page', kind: 'primary', run: () => go('project', m.source, m.projectId, 'about', id) }, { label: 'Close' }].filter(Boolean))
  }
  const shown = () => {
    const s = { name: (a, b) => a.name.localeCompare(b.name), added: (a, b) => (b.added || 0) - (a.added || 0), size: (a, b) => b.size - a.size }[sort], f = { all: () => true, on: m => m.enabled, off: m => !m.enabled, updates: m => upd(m.file), local: m => !m.source, deps: m => m.auto }[filter]
    return data.mods.filter(m => f(m) && `${m.name} ${m.file} ${m.modId} ${m.authors}`.toLowerCase().includes(q.toLowerCase())).sort(s)
  }
  const draw = () => {
    const l = shown()
    list.set(l)
    list.hidden = !l.length
    none.hidden = l.length > 0
    fill(none, data.mods.length ? empty('search', 'No mod matches', 'Change the search or the filter.') : empty('packs', 'No mods yet', 'Let QZI Boost add performance mods, or browse for the ones you like.', btn('Open QZI Boost', () => go('profile', id, 'boost'), 'bolt', 'primary'), btn('Browse mods', () => discoverFor(id, 'mod'), 'discover')))
    fill(issues, data.issues.slice(0, 5).map(i => h('div.issue.' + (i.kind === 'conflict' ? 'warn' : 'error'), ico('warn', 18), h('p', i.text), i.dependency ? btn('Find it', () => discoverFor(id, 'mod', i.dependency), 'search', 'small') : i.kind !== 'duplicate' && btn('Disable', async () => { if (await ask('Disable this mod?', `${i.files.join(', ')} stays in the profile but is not loaded.`, 'Disable')) act('mods.toggle', { files: i.files, enabled: false }) }, null, 'small'))), data.issues.length > 5 && h('small.dim', `and ${data.issues.length - 5} more`))
    fill(foot, `${plural(data.mods.length, 'mod')}, ${data.mods.filter(m => !m.enabled).length} disabled, ${size(data.mods.reduce((a, m) => a + m.size, 0))}`)
    drawBar()
  }
  const drawBar = () => fill(actions, picked.size ? [h('span', `${picked.size} selected`), btn('Enable', () => act('mods.toggle', { files: files(), enabled: true })), btn('Disable', () => act('mods.toggle', { files: files(), enabled: false })), btn('Remove', () => remove(files()), 'trash', 'danger'), iconBtn('x', 'Clear selection', () => { picked.clear(); draw() })]
    : [updates.length ? jobBtn(`update:${id}`, `Update all (${updates.length})`, () => track([`update:${id}`, ...updates.map(u => `update:${id}:${u.file}`)], 'mods.update', { id, files: [] }), { icon: 'up', doneText: '' }) : btn('Check for updates', async e => { const b = e.currentTarget; b.disabled = true; const u = await call('mods.updates', { id }); b.disabled = false; if (u) { updates = u; toast(u.length ? `${plural(u.length, 'update')} available.` : 'All mods are up to date.', 'ok'); draw() } }, 'refresh'), btn('Add files', async () => { const f = await call('pick', { mode: 'many', title: 'Add mods', label: 'Mods', ext: ['jar'] }); if (f?.length) act('mods.add', { kind: 'mod', paths: f }, `${plural(f.length, 'file')} added.`) }, 'plus'), btn('Browse mods', () => discoverFor(id, 'mod'), 'discover', updates.length ? '' : 'primary')])
  const actions = h('div.acts'), none = h('div')
  const load = async () => { const v = await call('mods', { id }); if (v && list.isConnected) { data = v; updates = v.updates || []; draw() } }
  fill(bar, searchBox('', v => { q = v; draw() }, 'Search mods'), select([['all', 'All mods'], ['on', 'Enabled'], ['off', 'Disabled'], ['updates', 'With updates'], ['local', 'Local files'], ['deps', 'Dependencies']], filter, v => { filter = v; draw() }, 'Filter'), select([['name', 'Name'], ['added', 'Recently added'], ['size', 'Size']], sort, v => { sort = v; draw() }, 'Sort by'), actions)
  requestAnimationFrame(load)
  on('task.end', t => { if (t.profile === id) load() })
  on('mods.changed', load)
  return [issues, bar, list, none, foot]
}

function boostTab(id) {
  const p = profile(id)
  let preset = p.boost.preset || 'recommended'
  const box = h('div')
  const NAMES = [['max', 'Maximum FPS', 'Everything that raises FPS, lower visual detail'], ['balanced', 'Balanced', 'Higher FPS with the normal look'], ['quality', 'Visual quality', 'Long view distance and full effects'], ['lowend', 'Low-end PC', 'For older computers and little memory'], ['custom', 'Custom', 'Pick every optimization yourself'], ['vanilla', 'Vanilla', 'Turn all optimizations off']]
  const cards = h('div.presets')
  const drawCards = rec => fill(cards, NAMES.map(([v, t, d]) => h('button.preset', { 'aria-pressed': String(v === preset), onclick: () => { preset = v; drawCards(rec); load() } }, h('b', t), h('small', d), v === rec && h('em', 'Recommended'))))
  let options = true
  const load = () => fill(box, later(async () => {
    let plan = await rpc('boost.plan', { id, preset: preset === 'recommended' ? 'balanced' : preset })
    if (preset === 'recommended') { preset = plan.recommended; if (preset !== 'balanced') plan = await rpc('boost.plan', { id, preset }) }
    return plan
  }, plan => {
    drawCards(plan.recommended)
    if (plan.loader === 'vanilla') return empty('bolt', 'QZI Boost needs a mod loader', 'Performance mods run on Fabric, Quilt, Forge or NeoForge. Fabric has the most of them.', btn('Change loader', () => go('profile', id, 'settings'), 'gear', 'primary'))
    const chosen = new Set(plan.items.filter(i => i.selected).map(i => i.slug))
    const usable = plan.items.filter(i => i.usable), other = plan.items.filter(i => !i.usable)
    const line = i => h('div.boost' + (i.usable ? '' : '.no'), h('em', i.area), h('div', h('b', i.name, i.experimental && h('span.tag', 'Experimental')), h('small', i.usable ? i.what : i.reason)), h('small', i.enabled ? 'Active' : i.installed ? 'Disabled' : i.version || ''), i.usable && preset !== 'vanilla' && toggle(i.selected, v => { v ? chosen.add(i.slug) : chosen.delete(i.slug) }, i.name))
    return [
      h('div.apply', h('p', `Checked for Minecraft ${p.mc} on ${LOADERS[p.loader]}. ${plural(usable.length, 'optimization')} available, required libraries are added automatically.`), jobBtn(`boost:${id}`, preset === 'vanilla' ? 'Turn optimizations off' : 'Apply', async () => {
        if (preset === 'vanilla' && !await ask('Turn all optimizations off?', 'The optimization mods are disabled, not deleted.', 'Turn off')) return
        track([`boost:${id}`], 'boost.apply', { id, preset, slugs: [...chosen], options })
      }, { icon: 'bolt', cls: 'primary large', doneText: '' })),
      plan.options.length > 0 && h('section.card', row('Video settings for your computer', 'Writes these values to the Minecraft options of this profile. You can change them in the game.', toggle(options, v => { options = v }, 'Apply video settings')), h('div.opts', plan.options.map(o => h('span', h('small', o.label), h('b', o.shown))))),
      h('section.card', h('h2', 'Optimizations'), usable.map(line)),
      other.length > 0 && h('details.card', h('summary', `Not needed or not available (${other.length})`), other.map(line)),
      h('p.dim', `Memory: ${(plan.ram / 1024).toFixed(1)} GB is recommended for this computer and used automatically unless you set another value. More is not faster.`)
    ]
  }))
  load()
  on('task.end', t => { if (t.profile === id) load() })
  return [rendererCard(id), cards, box]
}

function filesTab(id, kind) {
  const label = { resourcepack: 'resource pack', shader: 'shader pack' }[kind]
  const box = later(() => rpc('files', { id, kind }), l => l.length ? h('div.lines', l.map(f => h('div.line', contentIcon(f), h('div', h('b', f.name), h('small', [f.version, size(f.size)].filter(Boolean).join(' · '))), f.projectId && btn('Versions', () => go('project', f.source, f.projectId, 'versions', id)), iconBtn('trash', `Remove ${f.name}`, async () => { if (await ask(`Remove ${f.name}?`, 'The file is deleted from this profile.', 'Remove', 'danger')) { await call('mods.remove', { id, kind, files: [f.file] }); box.reload() } })))) : empty('image', `No ${label}s yet`, kind === 'shader' ? 'Shaders need a shader mod such as Iris.' : 'Resource packs change textures and sounds.'))
  on('task.end', t => { if (t.profile === id) box.reload() })
  return [h('div.bar.end', btn('Add files', async () => { const f = await call('pick', { mode: 'many', title: `Add ${label}s`, label: 'ZIP files', ext: ['zip'] }); if (f?.length) { await call('mods.add', { id, kind, paths: f }); box.reload() } }, 'plus'), btn(`Browse ${label}s`, () => discoverFor(id, kind), 'discover', 'primary')), box]
}

function worldsTab(id) {
  const box = later(() => rpc('worlds', { id }), l => l.length ? h('div.lines', l.map(w => h('div.line', pic(w.icon && `/world/${id}/${encodeURIComponent(w.name)}`, 'pic', () => cube(w.name, 'pic')), h('div', h('b', w.name), h('small', `Played ${ago(w.at)} · ${size(w.size)}`)), btn('Back up', () => call('backup.create', { id, what: `world:${w.name}` }), 'save'), btn('Add data packs', () => discoverFor(id, 'datapack', '', w.name), 'plus'), iconBtn('folder', 'Open folder', () => call('open.folder', { id, sub: `saves/${w.name}` }))))) : empty('globe', 'No worlds yet', 'Worlds you create in this profile appear here.'))
  return box
}

function backupsTab(id) {
  const label = w => w === 'auto' ? 'Automatic: worlds and settings' : w === 'profile' ? 'Whole profile' : w === 'mods' ? 'Mods and configuration' : `World: ${w.slice(6)}`
  const box = later(() => rpc('backup.list', { id }), l => l.length ? h('div.lines', l.map(b => h('div.line', ico('save'), h('div', h('b', label(b.what)), h('small', `${date(b.at)}, ${new Date(b.at * 1000).toLocaleTimeString('en', { hour: '2-digit', minute: '2-digit' })} · ${size(b.size)}`)), btn('Restore', async () => {
    if (!await ask('Restore this backup?', `${label(b.what)} will be replaced by the backup from ${date(b.at)}. The current state is backed up first.`, 'Restore')) return
    if (await call('backup.restore', { id, file: b.file })) { toast('The backup was restored.', 'ok'); box.reload() }
  }, 'back'), iconBtn('trash', 'Delete backup', async () => { if (await ask('Delete this backup?', 'It cannot be recovered.', 'Delete', 'danger')) { await call('backup.delete', { id, file: b.file }); box.reload() } })))) : empty('save', 'No backups yet', 'Before mod updates and on the schedule in the settings, the launcher makes one automatically.'))
  on('task.end', t => { if (t.profile === id) box.reload() })
  return [h('div.bar.end', btn('Back up mods', () => call('backup.create', { id, what: 'mods' }), 'packs'), btn('Back up everything', () => call('backup.create', { id, what: 'profile' }), 'save', 'primary')), box]
}

function consoleTab(id) {
  let all = [], q = '', level = '', follow = true, paused = false, file = ''
  const list = vlist(20, l => h('div.log.l-' + l.l.toLowerCase(), q ? mark(l.t, q) : l.t), 'term fillh selectable'), count = h('small.dim')
  const shown = () => all.filter(l => (!level || (level === 'ERROR' ? ['ERROR', 'FATAL'].includes(l.l) : l.l === level)) && (!q || l.t.toLowerCase().includes(q.toLowerCase())))
  const draw = append => {
    const l = shown()
    list.set(l, append)
    if (follow) requestAnimationFrame(list.bottom)
    count.textContent = `${l.length.toLocaleString('en')} lines` + (paused ? ', paused' : '')
  }
  const load = async () => { const v = file ? await call('log.read', { id, file }) : await call('console', { id }); if (v) { all = v; draw() } }
  const source = select([['', 'Live output']], '', v => { file = v; load() }, 'Log')
  rpc('logs', { id }).then(l => source.add(...l.slice(0, 40).map(x => [x.file, `${x.file.split('/')[1]} (${ago(x.at)})`])), () => {})
  const auto = h('button.chip', { 'aria-pressed': 'true', onclick: () => { follow = !follow; auto.setAttribute('aria-pressed', String(follow)); if (follow) list.bottom() } }, 'Auto-scroll')
  const pause = h('button.chip', { 'aria-pressed': 'false', onclick: () => { paused = !paused; pause.setAttribute('aria-pressed', String(paused)); paused ? draw(true) : load() } }, 'Pause')
  // The output is sent only while a console is open. Another tab draws the page again, so look a moment later.
  leaving.push(() => setTimeout(() => { if (!$('.term')) rpc('console.leave').catch(() => {}) }, 400))
  list.addEventListener('wheel', e => { if (e.deltaY < 0 && follow) auto.click() }, { passive: true })
  on('log', m => {
    if (m.id !== id || file || paused) return
    const cut = all.length + m.lines.length > 20000
    all = cut ? [...all, ...m.lines].slice(-20000) : (all.push(...m.lines), all)
    draw(!cut && !q && !level)
  })
  on('running.new', () => { if (running(id) && !file) load() })
  requestAnimationFrame(load)
  const text = () => shown().map(l => l.t).join('\n')
  return [h('div.bar', source, searchBox('', v => { q = v; draw() }, 'Search the log'), select([['', 'All levels'], ['INFO', 'Info'], ['WARN', 'Warnings'], ['ERROR', 'Errors'], ['DEBUG', 'Debug']], '', v => { level = v; draw() }, 'Level'), auto, pause,
    h('div.acts', iconBtn('copy', 'Copy', () => copy(text())), iconBtn('save', 'Save as file', () => call('save.text', { name: `${id}.log`, text: text() })), iconBtn('trash', 'Clear live output', async () => { await call('console.clear', { id }); if (!file) { all = []; draw() } }))), list, count]
}
function mark(t, q) {
  const i = t.toLowerCase().indexOf(q.toLowerCase())
  return i < 0 ? t : [t.slice(0, i), h('mark', t.slice(i, i + q.length)), t.slice(i + q.length)]
}

function findingsView(id, r) {
  const run = async a => {
    const edit = patch => call('profile.edit', { id, patch })
    if (a.do === 'repair') repair(id)
    else if (a.do === 'libraries') repair(id, true)
    else if (a.do === 'accounts') go('accounts')
    else if (a.do === 'settings') go('profile', id, 'settings')
    else if (a.do === 'mods' || a.do === 'updates') go('profile', id, 'mods')
    else if (a.do === 'backups') go('profile', id, 'backups')
    else if (a.do === 'log') go('profile', id, 'console')
    else if (a.do === 'find') discoverFor(id, 'mod', a.arg)
    else if (a.do === 'resetJava' && await ask('Use the recommended Java?', 'Your custom Java path is removed from this profile and from the global settings.', 'Use it')) { set({ javaPath: '' }); if (await edit({ javaPath: '' })) toast('The launcher now chooses Java automatically.', 'ok') }
    else if (a.do === 'resetArgs' && await ask('Remove custom Java arguments?', 'They are removed from this profile and from the global settings.', 'Remove')) { set({ jvmArgs: '' }); if (await edit({ jvmArgs: '' })) toast('Custom arguments were removed.', 'ok') }
    else if (a.do === 'disable' && await ask('Disable these mods?', `${a.arg.join(', ')} will stay in the profile but not be loaded.`, 'Disable')) { if (await call('mods.toggle', { id, files: a.arg, enabled: false }) !== undefined) { toast('Disabled. Try starting the game again.', 'ok'); refresh() } }
  }
  return r.findings.length ? h('div.findings', r.findings.map(f => h('section.card.finding.' + f.severity, ico('warn'), h('div', h('h3', f.title), h('p', f.text), h('div.acts', f.actions.map((a, i) => btn(a.label, () => run(a), null, i ? '' : 'primary')))))))
    : empty('check', 'No problems found', 'The last log, crash reports and installed mods look fine.')
}
function diagnosticsTab(id) {
  const box = later(() => rpc('diagnose', { id }), r => [r.crash && h('p.dim', `Based on ${r.crash.file} from ${ago(r.crash.at)}, the last log and your mods.`), findingsView(id, r)])
  on('task.end', t => { if (t.profile === id) box.reload() })
  return [h('div.bar.end', btn('Check again', box.reload, 'refresh', 'primary'), btn('View logs', () => go('profile', id, 'console'), 'term'), btn('Start in Safe Mode', () => safeStart(profile(id)), 'shield'), btn('Repair game files', () => repair(id), 'refresh'), btn('Reinstall libraries', () => repair(id, true), 'packs')), box]
}

function ramControl(value, change, autoText) {
  const max = 32768, out = h('output'), r = h('input', { type: 'range', min: 0, max: 16384, step: 512, value, 'aria-label': 'Memory', oninput: () => { draw(); save() } })
  const draw = () => { out.textContent = +r.value ? `${(r.value / 1024).toFixed(1)} GB` : autoText; r.style.setProperty('--v', r.value / r.max * 100 + '%') }
  const save = debounce(() => change(+r.value), 250)
  systemInfo().then(s => { r.max = Math.min(max, Math.floor(s.ram * .8 / 512) * 512); r.value = value; draw() })
  draw()
  return h('div.slider', r, out)
}
function javaControl(value, change) {
  const i = h('input', { value, placeholder: 'Automatic', spellcheck: false, 'aria-label': 'Java path' })
  const check = async v => {
    i.value = v
    if (!v) return change('')
    const j = await call('java.check', { path: v })
    if (j) { toast(`Java ${j.version} will be used.`, 'ok'); change(v) } else i.value = value
  }
  i.addEventListener('change', () => check(i.value.trim()))
  return h('div.pickrow', i, iconBtn('dots', 'Detected versions', async e => { const b = e.currentTarget, s = await systemInfo(); menu(b, [{ label: 'Automatic', icon: 'check', run: () => check('') }, ...s.java.map(j => ({ label: `Java ${j.version}`, icon: 'term', run: () => check(j.path) })), { label: 'Choose a file', icon: 'folder', run: async () => { const [f] = await call('pick', { title: 'Choose java.exe', label: 'Java', ext: ['exe'] }) || []; if (f) check(f) } }]) }))
}
const textControl = (value, change, placeholder = '', type = 'text') => h('input', { value, placeholder, type, spellcheck: false, autocomplete: 'off', 'aria-label': placeholder || 'Value', onchange: e => change(e.target.value.trim()) })
function resolution(w, h_, change, auto) {
  const a = h('input', { type: 'number', min: 0, max: 7680, value: w || '', placeholder: auto?.[0] || 'Width', 'aria-label': 'Width' }), b = h('input', { type: 'number', min: 0, max: 4320, value: h_ || '', placeholder: auto?.[1] || 'Height', 'aria-label': 'Height' })
  a.onchange = b.onchange = () => change(Math.max(0, +a.value | 0), Math.max(0, +b.value | 0))
  return h('div.res', a, '×', b)
}

function settingsTab(id) {
  const p = profile(id), g = S.settings, edit = patch => call('profile.edit', { id, patch })
  const image = async (slot, clear) => {
    const [path] = clear ? [''] : await call('pick', { title: `Choose a ${slot}`, label: 'Images', ext: ['png', 'jpg', 'jpeg', 'webp', 'gif'] }) || []
    if (path !== undefined) await call('profile.image', { id, slot, path })
  }
  const groups = [...new Set([...g.collections, ...S.profiles.map(x => x.collection)])].filter(Boolean)
  return [
    h('section.card', h('h2', 'Profile'),
      row('Name', '', textControl(p.name, v => v && edit({ name: v }), 'Name')),
      row('Icon', 'PNG, JPG, WEBP or GIF', h('div.acts', btn('Choose', () => image('icon')), p.icon && btn('Reset', () => image('icon', true)))),
      row('Banner', 'Shown on the card and at the top of this page', h('div.acts', btn('Choose', () => image('banner')), p.banner && btn('Reset', () => image('banner', true)))),
      row('Collection', '', select([['', 'None'], ...groups.map(x => [x, x])], p.collection, v => edit({ collection: v }), 'Collection')),
      p.origin && row('Imported from', p.origin.launcher, h('small.selectable', p.origin.path)),
      row('Version', version(p) + (p.loaderVersion ? ` (${p.loaderVersion})` : ''), btn('Change', () => {
        const picker = versionPicker(p.mc, p.loader, p.loaderVersion)
        modal('Change version', h('div.form', p.modCount > 0 && h('p', 'Installed mods may not support the new version. Mods are kept, and you can check them for updates afterwards. Opening a world in an older version can damage it.'), picker), [{ label: 'Cancel' }, { label: 'Change', kind: 'primary', run: async () => {
          const v = picker.value
          if (v.loader !== 'vanilla' && !picker.ok) return false
          if (p.modCount && g.autoBackup) call('backup.create', { id, what: 'mods' })
          if (v.loader === 'vanilla') v.loaderVersion = ''
          else if (!v.loaderVersion) { const l = await call('loaders', { loader: v.loader, mc: v.mc }); if (!l) return false; v.loaderVersion = (l.find(x => x.stable) || l[0]).version }
          if (await edit(v)) { await rpc('profiles').then(x => { S.profiles = x }); refresh() } else return false
        } }], { wide: true })
      }))),
    h('section.card', h('h2', 'Game'), h('p.dim', 'Values that are not set here come from the global settings.'),
      row('Memory', 'Automatic fits most profiles', ramControl(p.ram, v => edit({ ram: v }), g.ram ? 'Global' : 'Automatic')),
      row('Resolution', '', resolution(p.width, p.height, (width, height) => edit({ width, height }), [g.width, g.height])),
      row('Fullscreen', '', select([['', 'Global setting'], ['true', 'On'], ['false', 'Off']], p.fullscreen == null ? '' : String(p.fullscreen), v => edit({ fullscreen: v ? v === 'true' : null }), 'Fullscreen')),
      row('Java', 'Automatic installs the version Minecraft needs', javaControl(p.javaPath, v => edit({ javaPath: v }))),
      row('Java arguments', 'Only for advanced users', textControl(p.jvmArgs, v => edit({ jvmArgs: v }), 'None'))),
    h('section.card', h('h2', 'Manage'), h('div.acts', btn('Install or verify now', () => call('profile.install', { id }), 'down'), btn('Repair', () => repair(id), 'refresh'), btn('Duplicate', () => call('profile.duplicate', { id }), 'copy'), btn('Export', () => exportDialog(p), 'up'), btn('Delete profile', () => deleteProfile(p), 'trash', 'danger')))
  ]
}

// ── Discover ───────────────────────────────────────────────────────────────

const KIND_NAMES = { mod: 'Mod', modpack: 'Modpack', resourcepack: 'Resource pack', shader: 'Shader', datapack: 'Data pack' }
const KINDS = [['featured', 'Featured'], ['mod', 'Mods'], ['resourcepack', 'Resource packs'], ['shader', 'Shaders'], ['datapack', 'Data packs'], ['saved', 'Saved']]
const D = { kind: 'featured', source: 'modrinth', q: '', category: '', sort: 'relevance', target: '', world: '', mc: '', loader: '', side: '', open: false }
function discoverFor(id, kind, q = '', world = '') { Object.assign(D, { kind, q, target: id, category: '', world, sort: 'relevance' }); go('discover') }
const isSaved = (key, x) => S.settings[key].some(f => f.source === x.source && f.id === x.id)
function toggleSaved(key, x) {
  const l = S.settings[key], hit = isSaved(key, x)
  set({ [key]: hit ? l.filter(f => !(f.source === x.source && f.id === x.id)) : [...l, { source: x.source, id: x.id, title: x.title, icon: x.icon, kind: x.kind }] })
  toast(`${x.title} was ${hit ? 'removed from' : 'added to'} ${key === 'wishlist' ? 'your wishlist' : 'favorite mods'}.`, 'ok')
}
pages.discover = () => {
  const kinds = tabBar(KINDS, D.kind, k => { D.kind = k; D.category = ''; refresh() })
  if (D.target && !profile(D.target)) D.target = ''
  return [head('Discover', suggestBox()), kinds, targetBar(), D.kind === 'saved' ? savedPage() : D.kind === 'featured' ? featured() : browser(D.kind)]
}
/** The profile everything is checked against and installed to. */
function targetBar() {
  const p = profile(D.target)
  const why = p && p.renderer?.mode === 'vulkan' ? ' It renders with Vulkan, so other rendering mods are marked.' : ''
  return h('section.card.target', p ? profileIcon(p) : ico('library', 22), h('div', h('b', p ? `Installing to ${p.name}` : 'Choose where to install first'), h('small', p ? `Only what works with ${version(p)} is shown.${why}` : 'Then only compatible projects are shown and required mods are added automatically.')),
    select([['', 'No profile'], ...S.profiles.map(p => [p.id, `${p.name} (${version(p)})`])], D.target, v => { D.target = v; D.world = ''; refresh() }, 'Profile'))
}
/** Searches every kind of project and shows matches while typing. */
function suggestBox() {
  const input = h('input', { placeholder: 'Search mods, modpacks, shaders and packs', 'aria-label': 'Search everything on Discover', role: 'combobox', 'aria-expanded': 'false', spellcheck: false }), box = h('div.suggest', h('div.search', ico('search', 17), input))
  let list = null, items = [], at = -1, turn = 0
  const close = () => { if (list) leave(list); list = null; at = -1; turn++; input.setAttribute('aria-expanded', 'false') }
  const open = x => { close(); store.set('recent', [x.title, ...store.get('recent', []).filter(r => r !== x.title)].slice(0, 6)); go('project', x.source, x.id, 'about', x.kind === 'modpack' ? '' : D.target, x.kind) }
  const all = q => { close(); Object.assign(D, { kind: D.kind === 'featured' || D.kind === 'saved' ? 'mod' : D.kind, q, category: '' }); go('discover'); refresh() }
  const draw = () => {
    const rows = items.map((x, i) => h('button', { role: 'option', tabIndex: -1, 'aria-selected': String(i === at), onclick: () => x.id ? open(x) : (input.value = x.title, search()) }, x.id ? contentIcon(x) : ico('clock', 17), h('span', x.title), h('small', x.id ? `${KIND_NAMES[x.kind]} · ${num(x.downloads)}` : 'Recent')))
    if (!rows.length) return close()
    if (!list) { list = h('div.menu.glass', { role: 'listbox' }); box.append(list) }
    input.setAttribute('aria-expanded', 'true')
    fill(list, rows)
  }
  const search = debounce(async () => {
    const q = input.value.trim(), my = ++turn
    at = -1
    if (!q) { items = store.get('recent', []).map(title => ({ title })); return document.activeElement === input ? draw() : close() }
    const r = await rpc('search', { source: 'modrinth', kind: 'any', query: q, limit: 7 }).catch(() => null)
    if (my === turn && r && box.isConnected && document.activeElement === input) { items = r.hits; draw() }
  }, 130)
  input.addEventListener('input', search); input.addEventListener('focus', search)
  input.addEventListener('blur', () => setTimeout(() => { if (!box.contains(document.activeElement)) close() }, 120))
  input.addEventListener('keydown', e => {
    if (e.key === 'Escape') close()
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); if (list) { at = (at + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length; draw() } }
    if (e.key === 'Enter') { const x = items[at]; x?.id ? open(x) : all(x?.title || input.value.trim()) }
  })
  return box
}
function featured() {
  const p = profile(D.target), fit = { mc: p?.mc || '', profile: D.target }
  const shelf = (title, text, query, more) => h('section', h('div.shelfhead', h('div', h('h2', title), h('small', text)), btn('Show all', () => { Object.assign(D, { q: '', category: '', sort: 'relevance', mc: '', loader: '', side: '', open: false }, more); if (query.kind === 'modpack') go('modpacks'); else refresh() }, 'next', 'quiet')),
    later(() => rpc('search', { source: 'modrinth', limit: 12, ...fit, ...query, loader: ['mod', 'modpack'].includes(query.kind) && p && p.loader !== 'vanilla' ? p.loader : '' }), r => r.hits.length ? h('div.shelf.stagger', r.hits.map(x => shelfCard({ ...x, kind: query.kind }))) : h('p.dim', p ? `Nothing for ${version(p)}.` : 'Nothing here.'), h('div.shelf', Array.from({ length: 6 }, () => h('div.skel')))))
  return [shelf('Trending mods', 'Most downloaded among projects released in the last 90 days', { kind: 'mod', sort: 'downloads', days: 90 }, { kind: 'mod', sort: 'newest' }),
    shelf('Recommended optimization mods', 'The most used ones. QZI Boost picks a matching set for you.', { kind: 'mod', sort: 'downloads', category: 'optimization' }, { kind: 'mod', category: 'optimization', sort: 'downloads' }),
    shelf('Popular modpacks', 'Installed as a new profile', { kind: 'modpack', sort: 'downloads', mc: '', loader: '' }, {}),
    shelf('Recently updated', 'Mods with a new version', { kind: 'mod', sort: 'updated' }, { kind: 'mod', sort: 'updated' }),
    shelf('Popular shaders', '', { kind: 'shader', sort: 'downloads' }, { kind: 'shader', sort: 'downloads' })]
}
function shelfCard(x) {
  const open = () => go('project', x.source, x.id, 'about', x.kind === 'modpack' ? '' : D.target, x.kind)
  const key = jobKey(x), info = h('small.job'), get = h('button.ib', { title: `Install ${x.title}`, 'aria-label': `Install ${x.title}`, onclick: e => { e.stopPropagation(); install(x) } }, ico('down', 17))
  info.sync = () => {
    const t = jobOf(key), on = t && active(t), text = on ? jobText(t) : t?.state === 'done' ? 'Installed' : x.blocked ? 'Conflicts with your renderer' : x.description
    if (info.textContent !== text) info.textContent = text
    get.classList.toggle('ring', !!on)
    get.disabled = !!on
    get.style.setProperty('--v', on ? pct(t) / 100 : 0)
  }
  info.sync()
  return h('article', { onclick: open }, pic(x.shot, 'shot', () => h('span.shot')), h('div.sbody', contentIcon(x), h('div', h('button.link', { onclick: e => { e.stopPropagation(); open() } }, x.title), info), get))
}
function savedPage() {
  const part = (key, title, text, icon) => h('section.card', h('h2', title), S.settings[key].length ? [h('div.lines', S.settings[key].map(x => h('div.line', contentIcon(x), h('button.link', { onclick: () => go('project', x.source, x.id, 'about', D.target) }, x.title), jobBtn(jobKey(x), 'Install', () => install(x), { cls: '' }), iconBtn('x', 'Remove', () => { toggleSaved(key, x); refresh() })))), h('div.acts', btn('Install all in a profile', () => {
    const l = S.settings[key].filter(x => x.kind !== 'modpack' && x.kind !== 'datapack')
    chooseProfile('Install in', S.profiles, p => l.forEach(x => call('install', { profile: p.id, source: x.source, project: x.id, kind: x.kind, title: x.title })))
  }, 'down', 'primary'))] : h('p.dim', text))
  return [part('favoriteMods', 'Favorite mods', 'Mark mods you use everywhere with a heart, then add them all to a new profile at once.'), part('wishlist', 'Wishlist', 'Bookmark projects to look at later.')]
}
function browser(kind) {
  const pack = kind === 'modpack', grid = h('div.hits'), info = h('small.dim'), sentinel = h('div.sentinel')
  const target = () => pack ? null : profile(D.target)
  let offset = 0, total = 1, busy = false, turn = 0
  const more = async () => {
    if (busy || offset >= total) return
    busy = true
    const my = turn, t = target()
    if (!offset) fill(grid, loading(8, 'skel.hit'))
    try {
      const r = await rpc('search', { source: D.source, kind, query: D.q, category: D.category, sort: D.sort, offset, mc: t?.mc || D.mc, loader: ['mod', 'modpack'].includes(kind) ? t?.loader || D.loader : '', side: D.side, open: D.open, profile: t?.id || '' })
      if (my !== turn) return
      if (!offset) fill(grid)
      total = r.total
      offset += r.limit
      grid.append(...r.hits.map(x => hit({ ...x, kind })))
      info.textContent = total ? `${total.toLocaleString('en')} results` : ''
      if (!total) fill(grid, empty('search', 'Nothing found', t ? `No match for ${version(t)}. Try another word or search without a profile.` : 'Try another word or category.'))
    } catch (e) {
      if (my !== turn) return
      total = 0
      const key = /API key/.test(e.message)
      fill(grid, empty(key ? 'link' : 'warn', key ? 'Connect CurseForge' : 'The search did not work', key ? 'CurseForge requires a personal API key. It is free, takes a few minutes to request and is stored only on this computer.' : e.message, key ? btn('Add the key', () => go('settings', 'integrations'), 'gear', 'primary') : btn('Try again', restart, 'refresh')))
    } finally { if (my === turn) { busy = false; if (sentinel.isConnected && offset < total && sentinel.getBoundingClientRect().top < innerHeight + 300) more() } }
  }
  const restart = () => { turn++; offset = 0; total = 1; busy = false; more() }
  const cats = h('div.cats')
  const drawCats = async () => {
    fill(cats)
    const l = await rpc('categories', { source: D.source === 'all' ? 'modrinth' : D.source, kind }).catch(() => [])
    if (l.length && cats.isConnected) fill(cats, h('h3', 'Categories'), [{ id: '', name: 'All' }, ...l].map(c => h('button', { 'aria-pressed': String(D.category === c.id), onclick: e => { D.category = c.id; cats.querySelectorAll('button').forEach(b => b.setAttribute('aria-pressed', 'false')); e.currentTarget.setAttribute('aria-pressed', 'true'); restart() } }, cap(c.name.replace(/-/g, ' ')))))
  }
  const see = new IntersectionObserver(e => { if (e.some(x => x.isIntersecting)) more() }, { root: $('#main'), rootMargin: '600px' })
  leaving.push(() => { see.disconnect(); turn++ })
  requestAnimationFrame(() => { see.observe(sentinel); drawCats() })
  const filters = h('div.form')
  const drawFilters = () => {
    const pick = k => v => { D[k] = v; restart() }, mr = D.source !== 'curseforge', mc = h('div')
    // The profile already decides these two.
    if (!target()) gameVersions().then(v => fill(mc, h('label.field', 'Minecraft', select([['', 'Any version'], ...v.versions.filter(x => x.type === 'release').map(x => [x.id, x.id])], D.mc, pick('mc'), 'Minecraft version'))), () => {})
    fill(filters, !target() && mc, !target() && ['mod', 'modpack'].includes(kind) && h('label.field', 'Mod loader', select([['', 'Any loader'], ...Object.entries(LOADERS).slice(1)], D.loader, pick('loader'), 'Mod loader')),
      mr && kind === 'mod' && h('label.field', 'Runs on', select([['', 'Anywhere'], ['client', 'Client'], ['server', 'Server']], D.side, pick('side'), 'Runs on')), mr && ['mod', 'modpack'].includes(kind) && row('Open source', '', toggle(D.open, pick('open'), 'Open source only')))
  }
  drawFilters()
  const sorts = [['relevance', 'Relevance'], ['downloads', 'Downloads'], ['updated', 'Recently updated'], ['newest', 'Newest']]
  return h('div.browse', h('aside', h('label.field', 'Source', select([['modrinth', 'Modrinth'], ['curseforge', 'CurseForge'], ['all', 'Both together']], D.source, v => { D.source = v; D.category = ''; drawFilters(); drawCats(); restart() }, 'Source')), filters, cats),
  h('div.results', h('div.bar', searchBox(D.q, v => { D.q = v; restart() }, `Search ${{ modpack: 'modpacks', mod: 'mods', shader: 'shaders', resourcepack: 'resource packs', datapack: 'data packs' }[kind]}`), select(sorts, D.sort, v => { D.sort = v; restart() }, 'Sort by'), info), grid, sentinel))
}
function hit(x) {
  return h('article.hit', { onclick: () => go('project', x.source, x.id, 'about', x.kind === 'modpack' ? '' : D.target, x.kind) }, contentIcon(x, 'pic.l'), h('div', h('h3', h('button.link', { onclick: e => { e.stopPropagation(); go('project', x.source, x.id, 'about', x.kind === 'modpack' ? '' : D.target, x.kind) } }, x.title), h('small', x.author && `by ${x.author}`)), h('p', x.description), h('div.tags', h('span', ico('down', 13), num(x.downloads)), x.updated && h('span', ico('clock', 13), ago(x.updated)), (x.categories || []).slice(0, 3).map(c => h('span', cap(c.replace(/-/g, ' ')))))),
    x.shot && pic(x.shot, 'hshot', () => h('span')), x.blocked ? h('span.tag.no', { title: x.blocked }, 'Conflicts') : jobBtn(jobKey(x), 'Install', () => install(x), { has: () => isInstalled(x) }))
}
const jobKey = (x, v, p = x.kind === 'modpack' ? null : profile(D.target)) => [p?.id || '', x.source, x.id, v?.id || ''].join(':')
const isInstalled = x => x.kind !== 'modpack' && !!profile(D.target)?.content.some(c => c.projectId === x.id && c.source === x.source)
/** Installs the newest matching version, or asks for the profile and world first. */
function install(x, v) {
  const base = { source: x.source, project: x.id, kind: x.kind, title: x.title, version: v?.id }
  // Buttons with and without a profile, for the project and for one version, all show this download.
  const send = (p, world) => track([jobKey(x, null, p), jobKey(x, null, null), jobKey(x, v, p), jobKey(x, v, null)], 'install', { ...base, profile: p?.id, world })
  if (x.kind === 'modpack') return send()
  const into = async p => {
    if (v && x.kind === 'mod' && (!v.mc.includes(p.mc) || (v.loaders.length && !v.loaders.includes(p.loader) && !(p.loader === 'quilt' && v.loaders.includes('fabric'))))) return toast(`This version is not made for ${version(p)}.`, 'error')
    if (x.kind === 'mod' && p.loader === 'vanilla') return toast(`${p.name} has no mod loader. Change it in the profile settings first.`, 'error')
    if (x.kind !== 'datapack') return send(p)
    if (D.world && p.id === D.target) return send(p, D.world)
    const l = await call('worlds', { id: p.id })
    if (!l) return
    if (!l.length) return toast(`${p.name} has no worlds yet. Data packs belong to a world.`, 'error')
    const m = modal('Choose a world', h('div.lines', l.map(w => h('button.line', { onclick: () => { m.close(); send(p, w.name) } }, cube(w.name, 'pic'), h('div', h('b', w.name), h('small', `Played ${ago(w.at)}`)), ico('next', 17)))))
  }
  if (!S.profiles.length) return toast('Create a profile first.', 'error', { label: 'Create', run: newProfile })
  const t = profile(D.target)
  if (t) return into(t)
  chooseProfile(`Install ${x.title} in`, S.profiles.filter(p => x.kind !== 'mod' || p.loader !== 'vanilla'), into)
}

pages.project = (source, id, tab = 'about', target = '', kindHint = '') => {
  if (target) D.target = target
  return later(() => rpc('project', { source, id }), x => {
    // Data packs are listed as mods on Modrinth.
    if (kindHint) x.kind = kindHint
    const p = x.kind === 'modpack' ? null : profile(D.target), body = h('div.tab')
    const setTab = t => {
      here = ['project', source, id, t, target, kindHint]
      tabs.querySelectorAll('button').forEach((b, i) => b.setAttribute('aria-selected', String(names[i][0] === t)))
      fill(body, t === 'versions' ? versionsView(x, p) : t === 'gallery' ? h('div.shots', x.gallery.map(g => h('button', { onclick: () => modal(g.title || x.title, h('div.viewer', h('img', { src: httpsOnly(g.url), alt: g.title || '' })), [], { wide: true }) }, h('img', { src: httpsOnly(g.url), alt: g.title || '', loading: 'lazy' }), g.title && h('small', g.title)))) : h('div.about', rich(x.body, x.format), h('aside.card', h('dl.facts', [['Author', x.author], ['Downloads', num(x.downloads)], ['Updated', ago(x.updated)], ['License', x.license], ['Loaders', (x.loaders || []).map(l => LOADERS[l] || cap(l)).join(', ')], ['Minecraft', (x.mc || []).filter(v => /^[\d.]+$/.test(v)).slice(0, 14).join(', ')], ['Categories', (x.categories || []).map(cap).join(', ')]].filter(f => f[1]).map(([k, v]) => [h('dt', k), h('dd', v)])), x.url && btn('Open website', () => openUrl(x.url), 'link'))))
    }
    const names = [['about', 'About'], x.gallery?.length && ['gallery', 'Gallery', x.gallery.length], ['versions', 'Versions']].filter(Boolean)
    const tabs = tabBar(names, tab, setTab)
    setTab(tab)
    const saved = key => { const b = h('button.ib.large', { onclick: () => { toggleSaved(key, x); mark() } }, ico(key === 'wishlist' ? 'mark' : 'heart', 18)), mark = () => { b.classList.toggle('lit', isSaved(key, x)); b.title = key === 'wishlist' ? 'Wishlist' : 'Favorite mod'; b.setAttribute('aria-label', b.title) }; mark(); return b }
    return [h('div.projhead', iconBtn('back', 'Back', goBack, 'back'), contentIcon(x, 'pic.xl'), h('div', h('h1', x.title), h('p', x.description), x.distributable === false && h('p.bad', 'The author allows downloads only on the CurseForge website.')), h('div.acts', saved('wishlist'), x.kind === 'mod' && saved('favoriteMods'), jobBtn(jobKey(x), x.kind === 'modpack' ? 'Install as new profile' : p ? `Install to ${p.name}` : 'Install', () => install(x), { cls: 'primary large' }))), tabs, body]
  })
}
function versionsView(x, p) {
  const f = { mc: p?.mc || '', loader: x.kind === 'mod' && p ? p.loader : '' }, box = h('div')
  const load = () => fill(box, later(() => rpc('project.versions', { source: x.source, id: x.id, kind: x.kind, ...f }), l => {
    if (!l.length) return empty('clock', 'No version matches', 'Choose another Minecraft version or loader.')
    const have = p?.content.find(c => c.projectId === x.id)?.versionId
    const list = vlist(60, v => h('div.vers', h('em.' + v.type, v.type[0].toUpperCase()), h('div', h('b', v.number || v.name), h('small', `${date(v.date)} · ${num(v.downloads)} downloads · ${size(v.file.size || 0)}`)), h('small', v.mc.slice(0, 4).join(', ') + (v.mc.length > 4 ? ` +${v.mc.length - 4}` : '')), h('small', v.loaders.map(l => LOADERS[l] || cap(l)).join(', ')), btn('Changelog', () => showChangelog(x, v)), v.id === have ? h('span.tag', 'Installed') : jobBtn(jobKey(x, v), 'Install', () => install(x, v))), 'fillh')
    list.set(l)
    return list
  }))
  load()
  return [h('div.bar', select([['', 'All Minecraft versions'], ...(x.mc || []).map(v => [v, v])], f.mc, v => { f.mc = v; load() }, 'Minecraft version'), ['mod', 'modpack'].includes(x.kind) && select([['', 'All loaders'], ...Object.entries(LOADERS).slice(1)], f.loader, v => { f.loader = v; load() }, 'Loader')), box]
}
function showChangelog(x, v) {
  const names = { required: 'Requires', optional: 'Works with', incompatible: 'Not compatible with', embedded: 'Includes' }
  const deps = h('div.tags')
  Promise.all(v.deps.filter(d => d.projectId).slice(0, 12).map(d => rpc('project', { source: x.source, id: d.projectId }).then(q => h('span', `${names[d.type] || d.type} ${q.title}`), () => null))).then(l => fill(deps, l))
  modal(`${x.title} ${v.number || ''}`, [deps, v.changelog ? rich(v.changelog) : later(() => rpc('changelog.version', { source: x.source, project: x.id, version: v.id }), c => c.text ? rich(c.text, c.format) : h('p.dim', 'The author did not write a changelog.'), loading(3))], [{ label: 'Close' }, { label: 'Install', kind: 'primary', run: () => { setTimeout(() => install(x, v)) } }], { wide: true })
}

// ── Modpacks ───────────────────────────────────────────────────────────────

pages.modpacks = (tab = 'browse') => [head('Modpacks', btn('Import file', importFile, 'down', 'primary')), tabBar([['browse', 'Browse'], ['import', 'Import']], tab, t => go('modpacks', t)), tab === 'browse' ? browser('modpack') : [
  importPage()]]

// ── Downloads ──────────────────────────────────────────────────────────────

pages.downloads = () => {
  const box = h('div.tasks'), seen = new Map()
  const act = (t, what) => call('task', { id: t.id, do: what })
  const drawTask = t => {
    let e = seen.get(t.id)
    if (!e) { e = h('section.card.task'); seen.set(t.id, e) }
    const key = `${t.state}|${active(t) ? '' : t.error}`
    if (e.dataset.key !== key) {
      e.dataset.key = key
      e.className = `card task s-${t.state}`
      e.refs = { step: h('small'), side: h('small.side'), bar: h('div.prog', h('i')), files: h('div.files') }
      fill(e, ico({ done: 'check', failed: 'warn', cancelled: 'x', paused: 'pause' }[t.state] || 'down'), h('div.mid', h('div.tt', h('b', t.title), e.refs.side), e.refs.step, active(t) && e.refs.bar, active(t) && e.refs.files, t.error && h('p.bad', t.error)),
        h('div.acts', t.state === 'running' && iconBtn('pause', 'Pause', () => act(t, 'pause')), t.state === 'paused' && iconBtn('play', 'Resume', () => act(t, 'resume')), active(t) && iconBtn('x', 'Cancel', () => act(t, 'cancel')), ['failed', 'cancelled'].includes(t.state) && btn('Retry', () => act(t, 'retry'), 'refresh'), t.state === 'done' && t.result?.imported && btn('Report', () => importReport(t.result), 'info'), t.state === 'done' && t.result?.manual?.length > 0 && btn('Missing files', () => manualDialog(t.result.manual, t.result.profile || t.profile), 'warn'), t.state === 'done' && (t.result?.profile || t.profile) && btn('Open profile', () => go('profile', t.result?.profile || t.profile, 'mods'))))
    }
    const r = e.refs
    r.step.textContent = active(t) ? [t.state === 'queued' ? 'Waiting' : t.held ? 'Paused while Minecraft is running' : t.state === 'paused' ? 'Paused' : t.step, t.fileTotal > 0 && `${t.files} of ${t.fileTotal} files`].filter(Boolean).join(' · ') : { done: 'Finished', failed: 'Failed', cancelled: 'Cancelled' }[t.state] + (t.bytes ? ` · ${size(t.bytes)}` : '')
    r.side.textContent = active(t) && t.total ? [`${size(t.bytes)} of ${size(t.total)}`, t.speed > 1 && t.state === 'running' && `${size(t.speed)}/s`, t.eta > 0 && t.state === 'running' && `${t.eta < 60 ? t.eta + ' s' : duration(t.eta)} left`].filter(Boolean).join(' · ') : ''
    r.bar.firstChild.style.setProperty('--v', pct(t) / 100)
    r.bar.classList.toggle('wait', active(t) && !t.total && !t.fileTotal)
    if (active(t)) fill(r.files, t.active.filter(a => a.total > 500000).slice(0, 4).map(a => h('small', a.name, h('i', { style: { '--v': a.total ? a.done / a.total : 0 } }))))
    return e
  }
  const all = h('div.overall.card')
  const draw = () => {
    const l = [...S.tasks.values()].sort((a, b) => active(b) - active(a) || b.id - a.id), run = l.filter(active), total = run.reduce((a, t) => a + t.total, 0)
    all.hidden = !run.length
    if (run.length) fill(all, h('div.figure', h('b', `${size(run.reduce((a, t) => a + t.speed, 0))}/s`), h('small', `${plural(run.length, 'task')} in progress`)), h('div.prog', h('i', { style: { '--v': total ? run.reduce((a, t) => a + t.bytes, 0) / total : 0 } })))
    const want = l.length ? l.map(drawTask) : [empty('down', 'Nothing here yet', 'Downloads and installations appear here with their progress.')]
    // Moving nodes only when the order changed keeps focus and animations.
    if (want.length !== box.children.length || want.some((e, i) => box.children[i] !== e)) fill(box, want)
  }
  draw()
  on('tasks', draw)
  return [head('Downloads', btn('Clear finished', async () => { await call('task', { id: 0, do: 'clear' }); for (const [k, t] of S.tasks) if (!active(t)) S.tasks.delete(k); fire('tasks') }, 'trash')), all, h('div.bar', h('label.field.inline', 'Speed limit', select([[0, 'Unlimited'], [1024, '1 MB/s'], [2048, '2 MB/s'], [5120, '5 MB/s'], [10240, '10 MB/s'], [25600, '25 MB/s']], String(S.settings.speedLimit), v => set({ speedLimit: +v }), 'Speed limit'))), box]
}

// ── Accounts and skins ─────────────────────────────────────────────────────

pages.accounts = () => {
  const a = S.accounts, cur = a.accounts.find(x => x.uuid === a.active)
  on('accounts.new', () => refresh())
  const signIn = a.configured && btn(a.accounts.length ? 'Add account' : 'Sign in with Microsoft', () => login(), 'user', 'primary')
  const others = h('section.card', { hidden: true })
  if (a.configured) call('accounts.found').then(l => {
    l = (l || []).filter(x => !a.accounts.some(y => y.uuid === x.uuid))
    others.hidden = !l.length
    fill(others, h('h2', 'From your other launchers'), h('p.dim', 'You confirm each account once on the Microsoft page. Passwords and sign-in tokens of other launchers are not copied.'),
      l.map(x => row(x.name, x.launcher, btn('Sign in', () => login(x), 'user'))))
  })
  return [head('Accounts', signIn),
    !a.configured && h('div.issue.warn', ico('info', 18), h('p', 'This version has no Microsoft sign-in.')),
    h('div.acclist', a.accounts.length ? a.accounts.map(x => h('section.card.account' + (x.uuid === a.active ? '.cur' : ''), face(x.skin, 56), h('div', h('h3', x.name), h('small.selectable', x.uuid.replace(/(.{8})(.{4})(.{4})(.{4})(.{12})/, '$1-$2-$3-$4-$5')), x.uuid === a.active && h('span.tag', 'Active')), h('div.acts', x.uuid !== a.active && btn('Use this account', () => call('account.select', { id: x.uuid })), iconBtn('copy', 'Copy UUID', () => copy(x.uuid)), iconBtn('trash', 'Sign out', async () => { if (await ask(`Sign out ${x.name}?`, 'The saved sign-in is removed from this computer.', 'Sign out', 'danger')) call('account.remove', { id: x.uuid }) })))) : empty('user', 'No account yet', 'Your password is entered only on the Microsoft website. The launcher never sees it.')),
    others,
    skinStudio(cur)]
}
async function login(from) {
  if (!S.accounts.configured) return toast('Microsoft sign-in is not available in this version.', 'error')
  const body = h('div.login', h('p', 'Opening your browser…'))
  let done = false
  const m = modal('Sign in with Microsoft', body, [{ label: 'Cancel' }], { onclose: () => { off(); if (!done) call('login.cancel') } })
  const off = on('login', c => fill(body, h('p', 'Finish signing in on the Microsoft page in your browser' + (from ? ` with the account of ${from.name}` : '') + '. This window closes by itself.'), h('div.acts', btn('Open the page again', () => openUrl(c.url), 'link'))), true)
  try {
    const a = await rpc('login', { mail: from?.mail || '' })
    done = true
    m.close()
    S.accounts = { ...S.accounts, ...a }
    toast(`Signed in as ${a.accounts.find(x => x.uuid === a.active)?.name}.` + (from && from.uuid !== a.active ? ` You chose a different account than ${from.name}.` : ''), 'ok')
    fire('accounts.new')
  } catch (e) {
    done = true
    if (e.message !== 'Sign-in cancelled.') { m.close(); toast(e.message, 'error') }
  }
}
function skinStudio(cur) {
  const canvas = h('canvas.skin3d', { tabIndex: 0, 'aria-label': '3D skin preview. Drag or use the arrow keys to rotate.' }), lib = h('div.skins'), capes = h('div.skins')
  const v = skinView(canvas)
  leaving.push(() => v?.stop())
  let shown = { url: cur ? skinUrl(cur.skin) : '', slim: !!cur?.slim, file: '' }, list = []
  const wear = btn('Use this skin', async e => { const b = e.currentTarget; b.disabled = true; const r = await call('skin.apply', { file: shown.file }); b.disabled = false; if (r) toast('Your skin was changed.', 'ok') }, 'check', 'primary')
  const model = segmented([['classic', 'Classic'], ['slim', 'Slim']], shown.slim ? 'slim' : 'classic', async m => { shown.slim = m === 'slim'; v?.model(shown.slim); if (shown.file) list = await call('skin.edit', { file: shown.file, slim: shown.slim }) || list }, 'Arm width')
  const look = s => {
    shown = s
    v?.skin(s.url, s.slim)
    model.querySelectorAll('button').forEach((b, i) => b.setAttribute('aria-pressed', String((i === 1) === !!s.slim)))
    wear.hidden = !s.file || !cur
    draw()
  }
  const add = async () => {
    const [path] = await call('pick', { title: 'Choose a skin', label: 'Skins', ext: ['png'] }) || []
    if (!path) return
    list = await call('skin.add', { path, name: path.split(/[\\/]/).pop().replace(/\.png$/i, '') }) || list
    const s = list[list.length - 1]
    if (!s) return
    if (await isSlim('/skin/' + s.file)) list = await call('skin.edit', { file: s.file, slim: true }) || list
    look({ url: '/skin/' + s.file, slim: list[list.length - 1].slim, file: s.file })
  }
  const draw = () => fill(lib, cur && h('button.sk', { 'aria-pressed': String(!shown.file), onclick: () => look({ url: skinUrl(cur.skin), slim: cur.slim, file: '' }) }, face(cur.skin, 56), h('small', 'Current')), list.map(s => h('div.sk', { 'aria-pressed': String(shown.file === s.file) }, h('button', { onclick: () => look({ url: '/skin/' + s.file, slim: s.slim, file: s.file }) }, face('/skin/' + s.file, 56), h('small', s.name)), iconBtn('dots', 'More', e => menu(e.currentTarget, [{ label: 'Rename', icon: 'edit', run: async () => { const n = await prompt('Rename skin', s.name); if (n) { list = await call('skin.edit', { file: s.file, name: n }) || list; draw() } } }, { label: 'Delete', icon: 'trash', danger: true, run: async () => { if (await ask(`Delete ${s.name}?`, 'The skin is removed from your library.', 'Delete', 'danger')) { list = await call('skin.edit', { file: s.file, delete: true }) || list; look({ url: cur ? skinUrl(cur.skin) : '', slim: !!cur?.slim, file: '' }) } } }])))), h('button.sk.add', { onclick: add }, ico('plus', 26), h('small', 'Add skin')))
  rpc('skins').then(l => { list = l; draw() }, () => {})
  const cape = cur?.capes.find(c => c.active)
  v?.cape(cape ? skinUrl(cape.url) : '')
  look(shown)
  fill(capes, cur?.capes.length ? [h('button.sk', { 'aria-pressed': String(!cape), onclick: () => call('cape.set', { id: '' }) }, h('span.nocape', ico('x', 22)), h('small', 'No cape')), cur.capes.map(c => h('button.sk', { 'aria-pressed': String(c.active), onmouseenter: () => v?.cape(skinUrl(c.url)), onmouseleave: () => v?.cape(cape ? skinUrl(cape.url) : ''), onclick: () => call('cape.set', { id: c.id }) }, capeFront(c.url), h('small', c.name)))] : h('p.dim', cur ? 'This account has no official capes.' : 'Sign in to see your official capes.'))
  return h('section.studio', h('div.stage.card', v ? canvas : h('p.dim', 'The 3D preview needs WebGL.'), h('div.bar.center', h('button.chip', { 'aria-pressed': 'true', onclick: e => { const b = e.currentTarget, on_ = b.getAttribute('aria-pressed') !== 'true'; b.setAttribute('aria-pressed', String(on_)); v?.walk(on_) } }, 'Walk'), h('button.chip', { 'aria-pressed': 'true', onclick: e => { const b = e.currentTarget, on_ = b.getAttribute('aria-pressed') !== 'true'; b.setAttribute('aria-pressed', String(on_)); v?.layer(on_) } }, 'Outer layer'), model)), h('div', h('section.card', h('div.head', h('h2', 'Skins'), wear), lib), h('section.card', h('h2', 'Capes'), capes)))
}
function capeFront(url) {
  const c = h('canvas.face', { width: 10, height: 16, style: { width: '40px', height: '64px' } }), i = new Image()
  i.onload = () => { const k = i.width / 64; c.getContext('2d').drawImage(i, k, k, 10 * k, 16 * k, 0, 0, 10, 16) }
  i.src = skinUrl(url)
  return c
}

// ── Settings ───────────────────────────────────────────────────────────────

const SECTIONS = [['general', 'General'], ['appearance', 'Appearance'], ['rendering', 'Rendering'], ['game', 'Java & game'], ['downloads', 'Downloads'], ['integrations', 'Integrations'], ['storage', 'Storage'], ['experimental', 'Experimental'], ['about', 'About']]
pages.settings = (tab = 'general') => {
  const s = S.settings, t = (k, title, text, after) => row(title, text, toggle(s[k], v => { set({ [k]: v }); after?.() }, title))
  const body = {
    general: () => [h('section.card', h('h2', 'When the game starts'), row('Launcher window', 'Closing frees almost all launcher memory while you play', segmented([['keep', 'Keep open'], ['minimize', 'Minimize'], ['close', 'Close']], s.onLaunch, v => set({ onLaunch: v }), 'Launcher window')), t('reopen', 'Show the launcher after the game', 'Opens the window again when Minecraft closes'), t('pauseWhilePlaying', 'Pause downloads while playing', 'Running downloads and backups wait until the game is closed')),
      backupSettings(),
      h('section.card', h('h2', 'Keyboard'), h('dl.facts.keys', SHORTCUTS.map(([k, v]) => [h('dt', k.split('+').map(x => h('kbd', x))), h('dd', v)])))],
    appearance: appearanceSettings,
    rendering: renderingSettings,
    experimental: () => [h('section.card', h('h2', 'Experimental features'), h('p.dim', 'These work, but are heavier or less tested than the rest.'), t('experimental', 'Experimental optimizations', 'Shows alpha-quality mods such as C2ME in QZI Boost. Back up your worlds first.'), t('experimentalGlass', 'Real glass', 'Blurs what lies behind every card. Uses clearly more of the graphics card.'))],
    game: () => [h('section.card', h('h2', 'Defaults for all profiles'), h('p.dim', 'Each profile can use its own values.'), row('Memory', 'Automatic picks a value for your computer', ramControl(s.ram, v => set({ ram: v }), 'Automatic')), row('Resolution', '', resolution(s.width, s.height, (width, height) => set({ width: width || 1280, height: height || 720 }))), t('fullscreen', 'Start in fullscreen', ''), row('Java', 'Automatic installs the version Minecraft needs', javaControl(s.javaPath, v => set({ javaPath: v }))), row('Java arguments', 'Extra arguments rarely improve performance', textControl(s.jvmArgs, v => set({ jvmArgs: v }), 'None')))],
    downloads: () => [h('section.card', h('h2', 'Speed'), row('Speed limit', 'In KB per second. 0 means unlimited.', h('input', { type: 'number', min: 0, value: s.speedLimit, 'aria-label': 'Speed limit', onchange: e => set({ speedLimit: Math.max(0, +e.target.value | 0) }) })), row('Files at the same time', 'Lower this on slow connections', select([4, 8, 16, 24, 32].map(n => [String(n), String(n)]), String(s.parallel), v => set({ parallel: +v }), 'Files at the same time')))],
    integrations: () => [h('section.card', h('h2', 'CurseForge'), h('p.dim', 'The key stays on this computer and is sent only to CurseForge.'), row('API key', '', textControl(s.curseforgeKey, v => set({ curseforgeKey: v }), 'Paste your key', 'password')), h('div.acts', btn('Get a key', () => openUrl('https://console.curseforge.com/'), 'link'), btn('Test the key', async () => { const r = await call('search', { source: 'curseforge', kind: 'mod', query: 'jei' }); if (r) toast(`CurseForge works: ${num(r.total)} results.`, 'ok') }, 'check'))),
      h('section.card', h('h2', 'In Minecraft'), t('badge', 'Show who uses QZI Launcher', 'An icon in front of the name, in the player list and above the head. You see it and others see yours. Works in Minecraft 1.21.11 with Fabric or Vanilla, without a mod. A shortened hash of your Minecraft id is sent to a server while you play, no name and no server. Changes apply at the next start of the game')),
      h('section.card', h('h2', 'Discord'), t('discordStatus', 'Show my status on Discord', 'Friends see your server, singleplayer or that you are in the launcher, with buttons to download the launcher and to join. Servers reached by an IP address are shown as private.'))],
    storage: storageSettings,
    about: () => [h('section.card.aboutapp', h('img', { src: '/icon.png', alt: '', width: 72 }), h('div', h('h2', `QZI Launcher ${S.version}`), h('p.dim', 'Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.')), btn("What's new", changelog)),
      h('section.card', h('h2', 'Updates'), t('autoUpdate', 'Check for updates at start', 'Launcher updates are installed only after you confirm'), row('Update address', 'Empty: new versions come from GitHub. Or the HTTPS address of an update manifest', textControl(s.updateUrl, v => { set({ updateUrl: v }); updateInfo = null }, 'https://')), h('div.acts', btn('Check now', async () => { await new Promise(r => setTimeout(r, 400)); updateInfo = null; const u = await updateCheck(); u.error ? toast(u.error, 'error') : u.available ? installUpdate() : toast('You have the newest version.', 'ok') }, 'refresh')))]
  }[tab]
  return [head('Settings'), h('div.setlay', h('nav.side', { 'aria-label': 'Settings' }, SECTIONS.map(([k, n]) => h('button', { 'aria-current': k === tab ? 'page' : null, onclick: () => { here = ['settings', k]; refresh() } }, n))), h('div', body()))]
}
const refreshAccounts = async () => { S.accounts = await call('accounts') || S.accounts; fire('accounts.new'); drawBar() }

// ── Search palette, notifications, shortcuts ───────────────────────────────

const SHORTCUTS = [['Ctrl+K', 'Search everything'], ['Ctrl+Enter', 'Play the last profile'], ['Ctrl+N', 'New profile'], ['Ctrl+I', 'Import a modpack'], ['Ctrl+1', 'Home, up to Ctrl 8 for Settings'], ['Ctrl+J', 'Notifications'], ['Alt+Left', 'Go back'], ['Esc', 'Close a dialog']]
function palette() {
  if ($('.palette')) return
  const input = h('input', { placeholder: 'Search profiles, settings, mods and actions', 'aria-label': 'Search everything', autofocus: true, spellcheck: false }), list = h('div.found')
  let items = [], at = 0, turn = 0
  const m = modal('Search', [h('div.search.big', ico('search'), input), list], [], { wide: true })
  m.box.classList.add('palette')
  const act = x => { m.close(); x.run() }
  const servers = []
  rpc('servers').then(l => { servers.push(...l); if (input.value) search() }, () => {})
  const base = () => [...servers.map(x => ({ t: x.name, s: `Join · ${x.address}`, i: 'server', run: () => connect(x) })), ...S.profiles.flatMap(p => [{ t: p.name, s: `Open · ${version(p)}`, e: () => profileIcon(p), run: () => go('profile', p.id, 'mods') }, { t: `Play ${p.name}`, s: version(p), i: 'play', run: () => launch(p) }]),
    ...NAV.map(([k, n, i]) => ({ t: n, s: 'Page', i, run: () => go(k) })), { t: 'Servers', s: 'Page', i: 'server', run: () => go('library', 'servers') }, { t: 'Screenshots', s: 'Page', i: 'image', run: () => go('library', 'gallery') }, ...SECTIONS.map(([k, n]) => ({ t: `${n} settings`, s: 'Settings', i: 'gear', run: () => go('settings', k) })),
    { t: 'QZI Import', s: 'Page', i: 'down', run: () => go('modpacks', 'import') }, { t: 'Restart in Safe Mode', s: 'Action', i: 'shield', run: async () => { if (await ask('Restart in Safe Mode?', 'The launcher starts once with software rendering and without animations.', 'Restart')) win('restart.safe') } }, { t: 'Find duplicate files', s: 'Action', i: 'copy', run: () => go('settings', 'storage') }, { t: 'New profile', s: 'Action', i: 'plus', run: newProfile }, { t: 'Import modpack', s: 'Action', i: 'down', run: importFile }, { t: 'Add server', s: 'Action', i: 'server', run: () => { go('library', 'servers'); editServer() } }, { t: S.settings.theme === 'light' ? 'Use dark theme' : 'Use light theme', s: 'Action', i: 'edit', run: () => set({ theme: S.settings.theme === 'light' ? 'dark' : 'light' }) }, { t: "What's new", s: 'Changelog', i: 'news', run: changelog }]
  const draw = () => {
    fill(list, items.length ? items.map((x, i) => h('button', { 'aria-selected': String(i === at), onmousemove: () => { if (at !== i) { at = i; mark() } }, onclick: () => act(x) }, x.e ? x.e() : ico(x.i, 18), h('span', x.t), h('small', x.s))) : h('p.dim', 'Nothing found.'))
  }
  const mark = () => [...list.children].forEach((e, i) => { e.setAttribute('aria-selected', String(i === at)); if (i === at) e.scrollIntoView({ block: 'nearest' }) })
  const online = debounce(async (q, my) => {
    const r = await rpc('search', { source: 'modrinth', kind: 'any', query: q, limit: 6 }).catch(() => null)
    if (r && my === turn) { items.push(...r.hits.slice(0, 5).map(x => ({ t: x.title, s: `${KIND_NAMES[x.kind] || 'Project'} · ${num(x.downloads)} downloads`, e: () => contentIcon(x), run: () => go('project', x.source, x.id, 'about', '', x.kind) }))); draw() }
  }, 220)
  const search = () => {
    const q = input.value.trim().toLowerCase()
    turn++; at = 0
    items = base().filter(x => x.t.toLowerCase().includes(q)).sort((a, b) => b.t.toLowerCase().startsWith(q) - a.t.toLowerCase().startsWith(q)).slice(0, 9)
    draw()
    if (q.length > 1) online(q, turn)
  }
  input.addEventListener('input', search)
  input.addEventListener('keydown', e => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); at = (at + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % (items.length || 1); mark() }
    if (e.key === 'Enter' && items[at]) { e.preventDefault(); act(items[at]) }
  })
  search()
}
function notifications() {
  notes.forEach(n => { n.seen = true })
  store.set('notes', notes)
  fire('notes')
  if ($('.drawer')) return
  const list = h('div.lines.stagger'), draw = () => fill(list, notes.length ? notes.map(n => h('div.line.n-' + n.kind, ico({ error: 'warn', ok: 'check' }[n.kind] || 'info', 18), h('div', h('span', n.text), h('small', ago(n.at))), iconBtn('x', 'Remove', () => reflow(list, () => { notes.splice(notes.indexOf(n), 1); store.set('notes', notes); draw() })))) : empty('bell', 'All quiet', 'Messages of the launcher are kept here.'))
  draw()
  ;[...list.children].forEach((e, i) => { e.dataset.key = i })
  modal('Notifications', list, [{ label: 'Clear all', run: () => { notes.length = 0; store.set('notes', notes); fire('notes') } }, { label: 'Close', kind: 'primary' }], { drawer: true })
}
addEventListener('keydown', e => {
  if (e.altKey && e.key === 'ArrowLeft') { e.preventDefault(); return goBack() }
  if (e.key === 'F5' || (e.ctrlKey && 'rpgfjk'.includes(e.key.toLowerCase()))) e.preventDefault()
  if (!e.ctrlKey || e.altKey || modalDepth) return
  const k = e.key.toLowerCase(), n = NAV[+k - 1]
  if (n) go(n[0])
  else if (k === 'k') palette()
  else if (k === 'j') notifications()
  else if (k === 'n') newProfile()
  else if (k === 'i') importFile()
  else if (k === 'enter' && S.profiles[0] && !running(S.profiles[0].id) && !taskOf(S.profiles[0].id)) launch(S.profiles[0])
})
addEventListener('mouseup', e => { if (e.button === 3) goBack() })

// ── Window frame and start ─────────────────────────────────────────────────

function drawBar() {
  const acc = S.accounts.accounts.find(a => a.uuid === S.accounts.active), run = [...S.tasks.values()].filter(active), unseen = notes.filter(n => !n.seen).length
  const total = run.reduce((a, t) => a + t.total, 0), v = total ? run.reduce((a, t) => a + t.bytes, 0) / total : 0
  fill($('#status'), run.length > 0 && h('button.ib.ring', { style: { '--v': v }, title: `${plural(run.length, 'download')}, ${Math.floor(v * 100)}%`, 'aria-label': 'Downloads', onclick: () => go('downloads') }, ico('down', 15)),
    h('button.ib' + (unseen ? '.dot' : ''), { title: 'Notifications (Ctrl+J)', 'aria-label': `Notifications, ${unseen} new`, onclick: notifications }, ico('bell', 18)),
    h('button.acc', { onclick: e => S.accounts.accounts.length > 1 ? menu(e.currentTarget, [...S.accounts.accounts.map(a => ({ label: a.name, icon: a === acc ? 'check' : 'user', run: () => call('account.select', { id: a.uuid }) })), '-', { label: 'Manage accounts', icon: 'gear', run: () => go('accounts') }]) : go('accounts') }, acc ? face(acc.skin, 22) : ico('user', 18), h('span', acc?.name || 'Sign in')))
}
function frame() {
  fill($('#find'), ico('search', 16), h('span', 'Search everything'), h('kbd', 'Ctrl K'))
  $('#find').onclick = palette
  fill($('#winctl'), h('button', { 'aria-label': 'Minimize', onclick: () => win('minimize') }, ico('min', 16)), h('button', { 'aria-label': 'Maximize', onclick: () => win('maximize') }, ico('max', 16)), h('button.close', { 'aria-label': 'Close', onclick: closeLauncher }, ico('x', 16)))
  fill($('#nav'), h('span.glide'), NAV.map(([k, n, i]) => h('button', { 'data-to': k, onclick: () => go(k), title: n }, ico(i, 21), h('span', n))))
  $('#nav').querySelectorAll('button').forEach((b, i) => { b.dataset.to = NAV[i][0] })
  $('#bar').addEventListener('mousedown', e => { if (e.button === 0 && !e.target.closest('button')) win(e.detail === 2 ? 'maximize' : 'drag') })
  for (const d of ['n', 's', 'e', 'w', 'ne', 'nw', 'se', 'sw']) document.body.append(h('div.edge.' + d, { onmousedown: () => win(d) }))
}
async function closeLauncher() {
  const n = [...S.tasks.values()].filter(active).length
  if (!n || await ask('Close the launcher?', `${plural(n, 'task')} will stop. Finished files are kept, so you can continue later.`, 'Close')) win('close')
}

on('profiles', reloadProfiles, true)
on('accounts', refreshAccounts, true)
on('notes', () => drawBar(), true)
on('maximized', v => document.documentElement.classList.toggle('max', v), true)
on('running', r => { S.running = r; fire('running.new') }, true)
on('task', t => {
  const old = S.tasks.get(t.id)
  S.tasks.set(t.id, t)
  if (!active(t) && old?.state !== t.state) {
    fire('task.end', t)
    const r = t.result || {}, isLaunch = t.title.startsWith('Launch ')
    if (t.state === 'failed') toast(`${t.title}: ${t.error}`, 'error', t.profile ? { label: 'Diagnose', run: () => go('profile', t.profile, 'diagnostics') } : null)
    else if (t.state === 'done' && r.restart) { toast(`Minecraft was moved. You can delete the folders profiles, shared and backups in ${r.old} when everything works.`, 'ok'); setTimeout(() => win('restart'), 2500) }
    else if (t.state === 'done' && !isLaunch) toast(`${t.title}: finished.`, 'ok', r.profile ? { label: 'Open', run: () => go('profile', r.profile, 'mods') } : null)
    if (r.problems?.length) importReport(r)
    if (r.manual?.length) manualDialog(r.manual, r.profile || t.profile)
    for (const s of r.skipped || []) toast(`${s.title} was skipped: ${s.reason}.`, 'info')
  }
  fire('tasks')
}, true)
on('tasks', (() => { let q; return () => { if (!q) q = setTimeout(() => { q = 0; drawBar() }, 250) } })(), true)
function crashed(c) {
  const p = profile(c.id)
  if (!p) return
  const vulkan = !c.recovered && p.renderer?.mode === 'vulkan'
  modal('Minecraft crashed', [c.recovered && h('div.issue.warn', ico('shield', 18), h('p', c.recovered), btn('Play again', () => launch(profile(c.id)), 'play', 'small primary')), vulkan && h('div.issue.warn', ico('cpu', 18), h('p', 'This profile renders with Vulkan. If the graphics are the cause, OpenGL may help.'), btn('Return to OpenGL', async () => { if (await call('renderer.revert', { id: c.id }) !== undefined) toast('This profile uses OpenGL again.', 'ok') }, 'back', 'small')), later(() => rpc('diagnose', { id: c.id }), r => r.findings.length ? findingsView(c.id, r) : empty('warn', 'No known cause found', 'The game closed unexpectedly. The last lines of the log may show why.'))], [!c.safe && { label: 'Try Safe Mode', icon: 'shield', run: () => { setTimeout(() => safeStart(p)) } }, { label: 'View log', run: () => go('profile', c.id, 'console') }, { label: 'Open diagnostics', kind: 'primary', run: () => go('profile', c.id, 'diagnostics') }].filter(Boolean), { wide: true })
  notes.unshift({ text: `${c.name} crashed (exit code ${c.code ?? 'unknown'}).`, kind: 'error', at: Math.floor(Date.now() / 1000), seen: true })
  store.set('notes', notes)
}
on('crash', crashed, true)
on('join', joinLink, true)
on('notice', t => toast(t, 'info'), true)
on('drag', v => document.documentElement.classList.toggle('dragging', v), true)
on('drop', async paths => {
  document.documentElement.classList.remove('dragging')
  const jars = paths.filter(p => /\.jar$/i.test(p)), rest = paths.filter(p => !/\.jar$/i.test(p)), cur = here[0] === 'profile' && profile(here[1])
  if (jars.length) {
    const add = async p => { if (await call('mods.add', { id: p.id, kind: 'mod', paths: jars }) !== undefined) { toast(`${plural(jars.length, 'mod')} added to ${p.name}.`, 'ok'); fire('mods.changed') } }
    cur ? add(cur) : S.profiles.length ? chooseProfile('Add mods to', S.profiles.filter(p => p.loader !== 'vanilla'), add) : toast('Create a profile first.', 'error')
  }
  for (const f of rest) {
    const kind = cur && ['resourcepack', 'shader'].includes(here[2]) && /\.zip$/i.test(f) && here[2]
    if (kind) { if (await call('mods.add', { id: cur.id, kind, paths: [f] }) !== undefined) refresh() } else importPath(f)
  }
}, true)
// Nothing moves while the launcher is in the background.
const idle = () => document.documentElement.classList.toggle('idle', document.hidden || !document.hasFocus())
for (const e of ['blur', 'focus']) addEventListener(e, idle)
document.addEventListener('visibilitychange', idle)
addEventListener('resize', debounce(() => glide(), 60))
matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => applyTheme())

async function start() {
  frame()
  const b = await rpc('boot')
  Object.assign(S, { settings: b.settings, profiles: b.profiles, accounts: b.accounts, running: b.running, version: b.version, modrinth: b.modrinth, tasks: new Map(b.tasks.map(t => [t.id, t])) })
  applyTheme()
  drawBar()
  show(['home'])
  document.documentElement.classList.add('ready')
  setTimeout(() => $('#boot').classList.add('gone'), 700)
  // Two frames later something is really on the screen.
  requestAnimationFrame(() => requestAnimationFrame(reportRenderer))
  if (S.settings.perfRecord) samplePerf()
  if (b.crash) crashed(b.crash)
  joinLink()
  if (S.settings.autoUpdate) updateCheck().then(u => u.available && toast(`Version ${u.version} of QZI Launcher is available.`, 'info', { label: 'Update', run: installUpdate }, true))
}
start()
