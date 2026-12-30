'use strict'
// Library with its views, filters and drag and drop, and QZI Import.

const libraryState = { q: '', sort: 'played', group: '', loader: '', mc: '', state: '', filters: false }
const launcherOf = p => p.origin?.launcher || ''

pages.library = (tab = 'profiles') => {
  const tabs = tabBar([['profiles', 'Profiles'], ['servers', 'Servers'], ['gallery', 'Screenshots']], tab, t => go('library', t))
  if (tab === 'servers') return [head('Library', btn('Add server', () => editServer(), 'plus', 'primary')), tabs, serversPage()]
  if (tab === 'gallery') return [head('Library'), tabs, gallery('')]
  const f = libraryState, grid = h('div.grid.stagger.' + S.settings.libraryView), chips = h('div.chips'), panel = h('section.card.filters'), info = h('small.dim'), cards = new Map()
  setTimeout(() => grid.classList.remove('stagger'), 900)

  const test = p => {
    const states = { updates: p.updates?.length > 0, imported: !!launcherOf(p), played: p.lastPlayed > 0, never: !p.lastPlayed, modded: p.loader !== 'vanilla', running: !!running(p.id) }
    return `${p.name} ${version(p)} ${launcherOf(p)} ${p.collection}`.toLowerCase().includes(f.q.toLowerCase()) && (!f.group || (f.group === '*' ? p.favorite : p.collection === f.group)) && (!f.loader || p.loader === f.loader) && (!f.mc || p.mc === f.mc) && (!f.state || states[f.state])
  }
  const place = p => { const i = S.settings.order.indexOf(p.id); return i < 0 ? 1e9 : i }
  const SORTS = { played: (a, b) => b.lastPlayed - a.lastPlayed || b.created - a.created, name: (a, b) => a.name.localeCompare(b.name), time: (a, b) => b.playtime - a.playtime, created: (a, b) => b.created - a.created, mods: (a, b) => b.modCount - a.modCount, manual: (a, b) => place(a) - place(b) || b.created - a.created }
  const sorted = () => [...S.profiles].sort((a, b) => (f.sort === 'manual' ? 0 : b.favorite - a.favorite) || SORTS[f.sort](a, b))
  const groups = () => [...new Set([...S.settings.collections, ...S.profiles.map(p => p.collection)])].filter(Boolean).sort()

  const drawChips = () => {
    if (f.group && f.group !== '*' && !groups().includes(f.group)) f.group = ''
    fill(chips, [['', 'All'], ['*', 'Favorites'], ...groups().map(g => [g, g])].map(([v, t]) => h('button.chip', { 'data-group': v, 'aria-pressed': String(f.group === v), onclick: () => { f.group = v; drawChips(); draw() } }, t)),
      h('button.chip.add', { onclick: async () => { const n = await prompt('New collection', '', 'Collection name', 'Create'); if (n && !groups().includes(n)) { set({ collections: [...S.settings.collections, n] }); drawChips() } } }, ico('plus', 14), 'Collection'),
      f.group && f.group !== '*' && h('button.chip.add', { onclick: async () => {
        if (!await ask(`Remove the collection “${f.group}”?`, 'The profiles inside it are kept.', 'Remove')) return
        const g = f.group
        for (const p of S.profiles.filter(p => p.collection === g)) await call('profile.edit', { id: p.id, patch: { collection: '' } })
        set({ collections: S.settings.collections.filter(x => x !== g) })
        f.group = ''; drawChips(); draw()
      } }, ico('trash', 14), 'Remove collection'))
  }
  // Cards are kept while their content is the same, so typing and dragging only move them.
  const card = p => {
    const key = JSON.stringify([p.name, p.mc, p.loader, p.icon, p.banner, p.favorite, p.modCount, p.playtime, p.lastPlayed, p.updates?.length, p.origin, p.pictures, !!running(p.id)])
    const old = cards.get(p.id)
    if (old?.key === key) return old.e
    const e = profileCard(p)
    cards.set(p.id, { key, e })
    return e
  }
  const draw = () => reflow(grid, () => {
    const l = sorted().filter(test)
    info.textContent = l.length === S.profiles.length ? plural(l.length, 'profile') : `${l.length} of ${plural(S.profiles.length, 'profile')}`
    fill(grid, l.length ? l.map(card) : S.profiles.length ? empty('search', 'No profile matches', 'Change the search, the filters or the collection.', btn('Reset filters', () => { Object.assign(f, { q: '', group: '', loader: '', mc: '', state: '' }); refresh() }, 'refresh')) : empty('library', 'No profiles yet', 'Create one or import it from another launcher.', btn('New profile', newProfile, 'plus', 'primary'), btn('Import', () => go('modpacks', 'import'), 'down')))
  })
  const drawPanel = () => {
    panel.hidden = !f.filters
    const versions = [...new Set(S.profiles.map(p => p.mc))].sort((a, b) => b.localeCompare(a, 'en', { numeric: true })), pick = k => v => { f[k] = v; draw() }
    fill(panel, select([['', 'Any loader'], ...Object.entries(LOADERS)], f.loader, pick('loader'), 'Mod loader'), select([['', 'Any Minecraft version'], ...versions.map(v => [v, v])], f.mc, pick('mc'), 'Minecraft version'),
      select([['', 'Any state'], ['updates', 'Updates available'], ['running', 'Running now'], ['played', 'Played before'], ['never', 'Never played'], ['modded', 'With mods'], ['imported', 'Imported']], f.state, pick('state'), 'State'), btn('Reset', () => { Object.assign(f, { loader: '', mc: '', state: '' }); drawPanel(); draw() }, 'refresh', 'quiet'))
  }
  const sortBox = select([['played', 'Last played'], ['name', 'Name'], ['time', 'Playtime'], ['created', 'Newest'], ['mods', 'Number of mods'], ['manual', 'My order']], f.sort, v => { f.sort = v; draw() }, 'Sort by')
  dragCards(grid, chips, async (id, group) => {
    const p = profile(id)
    if (group === '*') return favorite(p)
    await call('profile.edit', { id, patch: { collection: group } })
    toast(group ? `${p.name} is now in ${group}.` : `${p.name} is no longer in a collection.`, 'ok')
  }, ids => {
    // Hidden profiles keep their places; only the visible ones change among themselves.
    const all = sorted().map(p => p.id), slots = all.map((id, i) => ids.includes(id) ? i : -1).filter(i => i >= 0)
    slots.forEach((s, i) => { all[s] = ids[i] })
    f.sort = sortBox.value = 'manual'
    set({ order: all })
  })
  drawChips(); drawPanel(); draw()
  on('profiles.new', () => { drawChips(); draw() })
  on('running.new', draw)
  const filter = btn('Filters', () => { f.filters = !f.filters; filter.setAttribute('aria-expanded', String(f.filters)); drawPanel() }, 'filter')
  return [head('Library', btn('Import', e => menu(e.currentTarget, [{ label: 'From another launcher', icon: 'library', run: () => go('modpacks', 'import') }, { label: 'Modpack file', icon: 'packs', run: importFile }, { label: 'Game folder', icon: 'folder', run: importFolder }]), 'down'), btn('New profile', newProfile, 'plus', 'primary')), tabs,
    h('div.bar', searchBox(f.q, v => { f.q = v; draw() }, 'Search profiles'), sortBox, filter, info, h('div.acts', segmented([['grid', ico('grid', 17)], ['list', ico('rows', 17)], ['compact', ico('lines', 17)]], S.settings.libraryView, v => { set({ libraryView: v }); reflow(grid, () => { grid.className = 'grid ' + v }) }, 'View'))), panel, chips, grid]
}

function profileCard(p) {
  const view = h('div.pv'), open = () => go('profile', p.id, 'mods')
  // Resting on a card shows the player's own screenshots of that profile.
  let timer, shots, at = 0
  const show = async () => {
    shots ||= rpc('screenshots', { id: p.id }).catch(() => [])
    const l = await shots
    if (!timer || !l.length) return
    view.style.backgroundImage = `url("/screenshot/${p.id}/${encodeURIComponent(l[at++ % l.length].file)}")`
    view.classList.add('on')
    if (l.length > 1) timer = setTimeout(show, 2600)
  }
  const stop = () => { clearTimeout(timer); timer = 0; view.classList.remove('on') }
  leaving.push(stop)
  const run = running(p.id), origin = launcherOf(p)
  return h('article.pcard', { 'data-key': p.id, onclick: open, oncontextmenu: e => profileMenu(p, e), onmouseenter: () => { if (moving()) timer = setTimeout(show, 550) }, onmouseleave: stop }, h('div.bwrap', banner(p), view),
    h('div.top', h('button.ib' + (p.favorite ? '.lit' : ''), { title: 'Favorite', 'aria-label': 'Favorite', 'aria-pressed': String(p.favorite), onclick: e => { e.stopPropagation(); favorite(p) } }, ico('star', 17)), iconBtn('dots', 'More', e => { e.stopPropagation(); profileMenu(p, e.currentTarget) })),
    h('div.in', profileIcon(p), h('div', h('button.link', { onclick: e => { e.stopPropagation(); open() } }, p.name), h('small', version(p)), origin && h('small.from', `From ${origin}`)), playBtn(p.id)),
    h('div.meta', h('span', modText(p) || 'No mod loader'), h('span', p.playtime ? duration(p.playtime) : 'Not played'), h('span', run ? 'Playing now' : p.updates?.length ? plural(p.updates.length, 'update') : p.lastPlayed ? ago(p.lastPlayed) : '')))
}

/** Pointer based, because WebView2 hands native drags to the window for files from outside. */
function dragCards(grid, chips, toGroup, reordered) {
  grid.addEventListener('pointerdown', start => {
    const card = start.target.closest('.pcard')
    if (!card || start.button || start.target.closest('.play, .ib')) return
    const r = card.getBoundingClientRect(), dx = start.clientX - r.left, dy = start.clientY - r.top
    let ghost, chip, moved = false
    const move = e => {
      if (!ghost) {
        if (Math.hypot(e.clientX - start.clientX, e.clientY - start.clientY) < 7) return
        ghost = card.cloneNode(true)
        ghost.classList.add('ghost')
        Object.assign(ghost.style, { width: r.width + 'px', height: r.height + 'px' })
        const box = h('div.' + grid.className.replaceAll(' ', '.'), { style: { display: 'contents' } }, ghost)
        ghost.box = box
        document.body.append(box)
        card.classList.add('lifted')
        grid.classList.add('dragsort')
      }
      ghost.style.left = e.clientX - dx + 'px'
      ghost.style.top = e.clientY - dy + 'px'
      const under = document.elementFromPoint(e.clientX, e.clientY), next = under?.closest('[data-group]'), over = under?.closest('.pcard'), main = $('#main'), b = main.getBoundingClientRect()
      if (chip !== next) { chip?.classList.remove('over'); next?.classList.add('over'); chip = next }
      if (e.clientY < b.top + 60) main.scrollBy(0, -14)
      else if (e.clientY > b.bottom - 60) main.scrollBy(0, 14)
      // A card that is still gliding is ignored, otherwise two cards would keep swapping.
      if (over && over !== card && over.parentNode === grid && !over.getAnimations().some(a => !(a instanceof CSSTransition))) {
        const all = [...grid.children]
        moved = true
        reflow(grid, () => all.indexOf(over) > all.indexOf(card) ? over.after(card) : over.before(card))
      }
    }
    const end = e => {
      removeEventListener('pointermove', move); removeEventListener('pointerup', end); removeEventListener('pointercancel', end)
      if (!ghost) return
      addEventListener('click', x => { x.stopPropagation(); x.preventDefault() }, { capture: true, once: true })
      const to = card.getBoundingClientRect(), done = () => ghost.box.remove()
      if (moving()) ghost.animate([{ left: ghost.style.left, top: ghost.style.top }, { left: to.left + 'px', top: to.top + 'px', transform: 'none' }], { duration: 180, easing: 'ease-out' }).onfinish = done
      else done()
      card.classList.remove('lifted')
      grid.classList.remove('dragsort')
      chip?.classList.remove('over')
      if (chip && e.type === 'pointerup') toGroup(card.dataset.key, chip.dataset.group)
      else if (moved) reordered([...grid.children].map(c => c.dataset.key))
    }
    addEventListener('pointermove', move); addEventListener('pointerup', end); addEventListener('pointercancel', end)
  })
}

// ── QZI Import ─────────────────────────────────────────────────────────────

const PART_NAMES = { mods: 'Mods', config: 'Configurations', worlds: 'Worlds', resourcepacks: 'Resource packs', shaderpacks: 'Shader packs', screenshots: 'Screenshots', servers: 'Server list', settings: 'Minecraft settings', keybinds: 'Keybinds', java: 'Memory and Java arguments', other: 'Other mod data' }
const entryVersion = e => e.mc ? `${LOADERS[e.loader] || cap(e.loader || 'vanilla')} ${e.mc}` : 'Version not recognized'

function importPage() {
  const picked = new Map(), box = h('div.launchers'), bar = h('div.sticky.glass'), rows = new Map()
  let all = []
  const drawBar = () => {
    bar.hidden = !picked.size
    const total = [...picked.values()].reduce((a, e) => a + e.size, 0)
    fill(bar, h('div', h('b', `${plural(picked.size, 'profile')} selected`), h('small', ` about ${size(total)}`)), h('div.acts', btn('Clear', () => { picked.clear(); rows.forEach(r => r.sync()); drawBar() }), btn('Review import', () => reviewImport([...picked.values()], () => { picked.clear(); rows.forEach(r => r.sync()); drawBar() }), 'next', 'primary')))
  }
  const line = e => {
    const check = h('input', { type: 'checkbox', 'aria-label': `Select ${e.name}`, tabIndex: -1 })
    const flip = () => { picked.has(e.key) ? picked.delete(e.key) : picked.set(e.key, e); r.sync(); drawBar() }
    const r = h('div.found-profile', { role: 'button', tabIndex: 0, onclick: flip, onkeydown: x => { if (x.key === ' ' || x.key === 'Enter') { x.preventDefault(); flip() } } }, check, foundIcon(e), h('div', h('b', e.name), h('small', entryVersion(e) + (e.restricted ? ' · only your own files' : ''))),
      h('small', plural(e.mods, 'mod')), h('small', size(e.size)), h('small', e.lastPlayed ? ago(e.lastPlayed) : 'Not played'), e.imported ? h('span.tag', 'Imported') : h('span'))
    r.sync = () => { check.checked = picked.has(e.key); r.classList.toggle('on', check.checked) }
    rows.set(e.key, r)
    return r
  }
  const draw = l => {
    all = l
    rows.clear()
    const names = [...new Set(l.map(e => e.launcher))]
    if (!l.length) return empty('library', 'No other launcher was found', 'Modrinth App, Prism Launcher, MultiMC, CurseForge App, Minecraft Launcher, ATLauncher, GDLauncher, FTB App and Lunar Client are looked for in their usual folders.', btn('Choose a folder', pickFolder, 'folder', 'primary'))
    return names.map(n => {
      const mine = l.filter(e => e.launcher === n)
      return h('section.card', h('div.head', h('h2', n, h('span.tag', String(mine.length))), btn('Select all', () => { const full = mine.every(e => picked.has(e.key)); mine.forEach(e => full ? picked.delete(e.key) : picked.set(e.key, e)); rows.forEach(r => r.sync()); drawBar() }, 'check', 'quiet small')), h('div.lines', mine.map(line)))
    })
  }
  const add = found => { fill(box, draw([...found, ...all.filter(e => !found.some(x => x.path === e.path && x.name === e.name))])); found.forEach(e => picked.set(e.key, e)); rows.forEach(r => r.sync()); drawBar() }
  const pickFolder = async () => {
    const [path] = await call('pick', { mode: 'folder', title: 'Choose a launcher, profile or game folder' }) || []
    if (!path) return
    const l = await call('import.open', { path })
    if (l) l.length ? add(l) : toast('No Minecraft profile was found in this folder.', 'error')
  }
  const search = later(() => rpc('import.detect'), l => { picked.clear(); fill(box, draw(l)); drawBar(); if (importWaiting) { const w = importWaiting; importWaiting = null; add(w) } return box }, loading(4, 'skel'))
  on('import.found', add)
  on('task.end', t => { if (t.result?.imported) setTimeout(search.reload, 400) })
  drawBar()
  return [h('section.card', h('div.head', h('div', h('h2', 'QZI Import'), h('p.dim', 'Your files are copied. The other launcher keeps everything as it is, and accounts or program files are never read.')), h('div.acts', btn('Search again', search.reload, 'refresh'), btn('Choose a folder', pickFolder, 'folder'), btn('Modpack file', importFile, 'packs')))), search, bar]
}
let importWaiting = null
/** Profiles found in a folder that was chosen or dropped somewhere else in the launcher. */
function importFound(l) {
  if (!l.length) return toast('No Minecraft profile was found in this folder.', 'error')
  importWaiting = l
  go('modpacks', 'import')
}
const foundIcon = e => pic(e.icon && `/found/${encodeURIComponent(e.key)}`, 'pic', () => cube(e.name, 'pic'))

/** Shows what will be copied, what may not work and lets the player leave parts out. */
function reviewImport(entries, done) {
  const plans = entries.map(e => ({ e, off: new Set(), name: e.name, mc: e.mc, loader: e.loader, loaderVersion: e.loaderVersion, view: null }))
  let at = 0
  const box = h('div'), tabs = h('div.chips')
  const draw = () => {
    const p = plans[at]
    fill(tabs, plans.length > 1 && plans.map((x, i) => h('button.chip', { 'aria-pressed': String(i === at), onclick: () => { at = i; draw() } }, x.name)))
    p.view ||= later(() => rpc('import.preview', { key: p.e.key }), v => {
      p.data = v
      const choose = v.notes.some(n => n.level === 'choose')
      const picker = choose && versionPicker('', LOADERS[p.e.loader] ? p.e.loader : 'fabric')
      if (picker) { p.picker = picker }
      return h('div.form', h('div.bar', foundIcon(p.e), h('label.field', { style: { flex: '1' } }, 'Name', h('input', { value: p.name, maxLength: 80, oninput: x => { p.name = x.target.value } })), h('small', `${p.e.launcher}`, h('br'), entryVersion(p.e))),
        h('div.parts', v.parts.map(x => h('label.part' + (x.files || x.ram || x.args?.length ? '' : '.none'), h('input', { type: 'checkbox', checked: true, disabled: !(x.files || x.ram || x.args?.length), onchange: y => { y.target.checked ? p.off.delete(x.key) : p.off.add(x.key) } }), h('span', h('b', PART_NAMES[x.key] || x.key), h('small', partText(x)))))),
        h('section.card.report', h('h3', 'Compatibility report'), v.notes.map(n => h('p.lv-' + n.level, ico({ ok: 'check', bad: 'x', info: 'info' }[n.level] || 'warn', 17), h('span', n.text)))),
        picker)
    }, loading(5))
    fill(box, p.view)
  }
  draw()
  const m = modal(entries.length > 1 ? `Import ${plural(entries.length, 'profile')}` : `Import ${entries[0].name}`, [tabs, box], [{ label: 'Cancel' }, { label: 'Import', kind: 'primary', icon: 'down', run: async () => {
    // Every preview is needed: it tells which parts exist and whether a version must be chosen.
    for (const p of plans) p.data ||= await call('import.preview', { key: p.e.key })
    const missing = plans.findIndex(p => p.data?.notes.some(n => n.level === 'choose') && !p.picker?.value.mc)
    if (missing >= 0 || plans.some(p => !p.data)) { if (missing >= 0) { at = missing; draw(); toast(`Choose the Minecraft version of ${plans[missing].name}.`, 'error') } return false }
    const items = plans.map(p => ({ key: p.e.key, name: p.name.trim() || p.e.name, ...(p.picker ? p.picker.value : {}), parts: p.data.parts.map(x => x.key).filter(k => !p.off.has(k)) }))
    if (await call('import.start', { items }) === undefined) return false
    toast(`${plural(items.length, 'import')} started.`, 'info', { label: 'Progress', run: () => go('downloads') })
    done?.()
  } }], { wide: true })
  return m
}
function partText(x) {
  if (x.key === 'java') return [x.ram && `${(x.ram / 1024).toFixed(1)} GB`, x.args?.length > 0 && 'Java arguments'].filter(Boolean).join(', ') || 'Not set'
  if (x.key === 'keybinds') return x.files ? plural(x.files, 'key') : 'None'
  if (!x.files) return 'None'
  return x.key === 'worlds' && x.names?.length ? `${plural(x.names.length, 'world')}, ${size(x.size)}` : `${plural(x.files, 'file')}, ${size(x.size)}`
}
const importReport = r => modal('Import report', h('div.form', h('p', `${plural(r.files, 'file')} (${size(r.size || 0)}) copied from ${r.imported}. ${r.problems.length ? `${plural(r.problems.length, 'file')} could not be copied. The original files are unchanged, so you can try again.` : 'Everything was copied.'}`),
  r.problems.length > 0 && h('div.lines', r.problems.slice(0, 200).map(p => h('div.line', ico('warn', 17), h('div', h('b', p.file), h('small', p.error)))))), [{ label: 'Close' }, { label: 'Open profile', kind: 'primary', run: () => go('profile', r.profile, 'mods') }], { wide: true })
