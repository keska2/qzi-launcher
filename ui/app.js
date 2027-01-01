'use strict'
// Core of the interface: backend calls, elements, dialogs, lists and navigation.

const $ = (s, r = document) => r.querySelector(s)
const S = { settings: {}, profiles: [], accounts: { accounts: [] }, tasks: new Map(), running: [], version: '' }

// ── Backend ────────────────────────────────────────────────────────────────

const waiting = new Map()
let nextCall = 1
function rpc(cmd, args = {}) {
  return new Promise((ok, no) => {
    waiting.set(nextCall, { ok, no })
    window.ipc.postMessage(JSON.stringify({ id: nextCall++, cmd, args }))
  })
}
/** Like rpc, but shows the error and returns undefined. */
async function call(cmd, args) {
  try { return await rpc(cmd, args) } catch (e) { toast(e.message, 'error') }
}
const win = what => window.ipc.postMessage(JSON.stringify({ cmd: 'window', args: { do: what } }))

const listeners = new Map()
/** Listens until the current page is left. Pass keep=true for the whole session. */
function on(event, fn, keep) {
  if (!listeners.has(event)) listeners.set(event, new Set())
  listeners.get(event).add(fn)
  const off = () => listeners.get(event).delete(fn)
  if (!keep) leaving.push(off)
  return off
}
const fire = (event, data) => [...(listeners.get(event) || [])].forEach(f => f(data))

window.QZI = {
  reply(id, ok, data) {
    const w = waiting.get(id)
    waiting.delete(id)
    if (w) ok ? w.ok(data) : w.no(new Error(data))
  },
  event: (name, data) => fire(name, data)
}

// ── Elements ───────────────────────────────────────────────────────────────

/** h('div.card', {onclick}, 'text', child) */
function h(sel, props, ...kids) {
  const [tag, ...cls] = sel.split('.')
  const e = document.createElement(tag || 'div')
  if (cls.length) e.className = cls.join(' ')
  if (props && (props.nodeType || typeof props !== 'object' || Array.isArray(props))) { kids.unshift(props); props = null }
  for (const [k, v] of Object.entries(props || {})) {
    if (v == null || v === false) continue
    if (k.startsWith('on')) e.addEventListener(k.slice(2), v)
    else if (k === 'style') for (const [p, x] of Object.entries(v)) e.style.setProperty(p, x)
    else if (k in e && k !== 'list' && !k.startsWith('aria')) e[k] = v
    else e.setAttribute(k, v === true ? '' : v)
  }
  if (tag === 'button' && !props?.type) e.type = 'button'
  e.append(...kids.flat(3).filter(k => k != null && k !== false && k !== ''))
  return e
}
const fill = (e, ...kids) => (e.replaceChildren(...kids.flat(3).filter(k => k != null && k !== false && k !== '')), e)

const ICONS = {
  home: 'M4 11 12 4l8 7v9h-5v-6H9v6H4z', library: 'M4 5h6v6H4zM14 5h6v6h-6zM4 15h6v4H4zM14 15h6v4h-6z', discover: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM15.5 8.5l-2 5-5 2 2-5z',
  packs: 'M12 3l8 4.5v9L12 21l-8-4.5v-9zM4 7.5l8 4.5 8-4.5M12 12v9', user: 'M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM4 20c1-4 4-5.500 8-5.500s7 1.500 8 5.500', down: 'M12 4v11M7 11l5 5 5-5M5 20h14',
  gear: 'M4 7h9M17 7h3M4 17h3M11 17h9M15 5v4M9 15v4', play: 'M8 5l11 7-11 7z', stop: 'M7 7h10v10H7z', search: 'M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM16 16l4 4', bell: 'M6 16V11a6 6 0 1 1 12 0v5l1.500 2h-15zM10 20.500h4',
  plus: 'M12 5v14M5 12h14', x: 'M6 6l12 12M18 6 6 18', min: 'M6 12h12', max: 'M7 7h10v10H7z', dots: 'M4.500 12a.5.5 0 1 0 1 0a.5.5 0 1 0-1 0M11.500 12a.5.5 0 1 0 1 0a.5.5 0 1 0-1 0M18.500 12a.5.5 0 1 0 1 0a.5.5 0 1 0-1 0', star: 'M12 4l2.500 5.200 5.500.800-4 4 1 5.700-5-2.800-5 2.800 1-5.700-4-4 5.500-.800z',
  folder: 'M4 6h6l2 2h8v11H4z', trash: 'M5 7h14M10 7V4h4v3M7 7l1 13h8l1-13', copy: 'M9 9h11v11H9zM5 15H4V4h11v1', edit: 'M5 19l1-4L16 5l3 3L9 18z', back: 'M14 6l-6 6 6 6', next: 'M10 6l6 6-6 6', check: 'M5 12.500l4.500 4.500L19 7.500',
  warn: 'M12 4l9 16H3zM12 10v4M12 17h.01', info: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 11v5M12 8h.01', bolt: 'M13 3L5 14h6l-1 7 8-11h-6z', refresh: 'M19 8a8 8 0 1 0 1 6M20 4v5h-5', pause: 'M8 6v12M16 6v12', link: 'M14 5h5v5M19 5l-9 9M17 14v5H5V7h5',
  grid: 'M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z', rows: 'M4 5h16v5H4zM4 14h16v5H4z', lines: 'M4 6h16M4 12h16M4 18h16', gauge: 'M4 18a9 9 0 1 1 16 0M12 14l4-5M12 14h.01', filter: 'M4 6h16l-6 7v5l-4 2v-7z', shield: 'M12 3l7 3v5c0 5-3 8-7 10-4-2-7-5-7-10V6z', fire: 'M12 3c1 4 5 5 5 10a5 5 0 0 1-10 0c0-2 1-3 2-4 0 2 1 3 2 3 0-3-1-5 1-9z', layers: 'M12 4l9 5-9 5-9-5zM3 14l9 5 9-5',
  clock: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 7v5l3 2', heart: 'M12 20S4 15 4 9.500A4 4 0 0 1 12 8a4 4 0 0 1 8 1.500C20 15 12 20 12 20z', mark: 'M7 4h10v16l-5-4-5 4z', server: 'M4 5h16v6H4zM4 13h16v6H4zM7.500 8h.01M7.500 16h.01', image: 'M4 5h16v14H4zM4 16l5-5 4 4 2-2 5 4M15.500 9h.01',
  cpu: 'M7 7h10v10H7zM10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4', disk: 'M4 7c0-4 16-4 16 0v10c0 4-16 4-16 0zM4 7c0 4 16 4 16 0', up: 'M6 14l6-6 6 6', downs: 'M6 10l6 6 6-6', term: 'M4 5h16v14H4zM7 9l3 3-3 3M12.500 15H16', save: 'M5 4h11l3 3v13H5zM8 4v5h7V4M8 20v-6h8v6', news: 'M4 5h13v14H4zM17 9h3v10h-3M7 9h7M7 12.500h7M7 16h4', shirt: 'M8 4l4 2 4-2 5 4-3 4-2-1v9H8v-9l-2 1-3-4z', globe: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18'
}
function ico(name, size = 20) {
  const ns = 'http://www.w3.org/2000/svg', s = document.createElementNS(ns, 'svg'), p = document.createElementNS(ns, 'path')
  for (const [k, v] of Object.entries({ viewBox: '0 0 24 24', width: size, height: size, 'aria-hidden': 'true', class: 'ico' + (['play', 'stop'].includes(name) ? ' solid' : '') })) s.setAttribute(k, v)
  p.setAttribute('d', ICONS[name] || ICONS.info)
  s.append(p)
  return s
}
const btn = (label, onclick, icon, cls = '') => h('button.btn' + (cls && '.' + cls.replaceAll(' ', '.')), { onclick }, icon && ico(icon, 18), label && h('span', label))
const iconBtn = (icon, label, onclick, cls = '') => h('button.ib' + (cls && '.' + cls), { onclick, title: label, 'aria-label': label }, ico(icon, 18))

// ── Formats ────────────────────────────────────────────────────────────────

const plural = (n, one, many = one + 's') => `${num(n)} ${n === 1 ? one : many}`
const num = n => n >= 1e6 ? (n / 1e6).toFixed(1).replace('.0', '') + 'M' : n >= 1e4 ? Math.round(n / 1e3) + 'K' : String(Math.round(n || 0))
function size(b) {
  const u = ['B', 'KB', 'MB', 'GB', 'TB']
  let i = 0
  while (b >= 1000 && i < 4) { b /= 1024; i++ }
  return `${b < 10 && i > 1 ? b.toFixed(1) : Math.round(b)} ${u[i]}`
}
function duration(s) {
  if (s < 60) return s > 0 ? 'under a minute' : '0 min'
  const m = Math.floor(s / 60)
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h${m % 60 ? ` ${m % 60} min` : ''}`
}
/** Accepts seconds or a date string. */
function ago(t) {
  if (!t) return 'never'
  const s = Date.now() / 1000 - (typeof t === 'number' ? t : Date.parse(t) / 1000)
  if (s < 90) return 'just now'
  for (const [d, n] of [[31536000, 'year'], [2592000, 'month'], [86400, 'day'], [3600, 'hour'], [60, 'minute']]) if (s >= d) return `${Math.floor(s / d)} ${n}${Math.floor(s / d) === 1 ? '' : 's'} ago`
}
const date = t => new Date(typeof t === 'number' ? t * 1000 : t).toLocaleDateString('en', { day: 'numeric', month: 'short', year: 'numeric' })
const cap = s => s ? s[0].toUpperCase() + s.slice(1) : ''
const LOADERS = { vanilla: 'Vanilla', fabric: 'Fabric', forge: 'Forge', neoforge: 'NeoForge', quilt: 'Quilt' }
const hue = s => [...String(s)].reduce((a, c) => (a * 31 + c.charCodeAt(0)) >>> 0, 7) % 360
const debounce = (f, ms) => { let t; return (...a) => { clearTimeout(t); t = setTimeout(() => f(...a), ms) } }
const store = { get: (k, d) => { try { return JSON.parse(localStorage[k]) } catch { return d } }, set: (k, v) => { localStorage[k] = JSON.stringify(v) } }
const profile = id => S.profiles.find(p => p.id === id)
const active = t => ['queued', 'running', 'paused'].includes(t.state)

// ── Pictures ───────────────────────────────────────────────────────────────

const httpsOnly = u => typeof u === 'string' && (u.startsWith('https://') || u.startsWith('/') || u.startsWith('data:image/')) ? u : ''
function pic(src, cls, fallback) {
  src = httpsOnly(src)
  if (!src) return fallback()
  const i = h('img.' + cls, { src, alt: '', loading: 'lazy', decoding: 'async', draggable: false })
  i.addEventListener('error', () => i.replaceWith(fallback()))
  return i
}
/** The block every profile gets until it has its own picture. */
function cube(seed, cls = '') {
  const e = h('span.cube' + (cls && '.' + cls), { 'aria-hidden': 'true' }), ns = 'http://www.w3.org/2000/svg', s = document.createElementNS(ns, 'svg')
  s.setAttribute('viewBox', '0 0 48 48')
  e.style.setProperty('--h', hue(seed))
  for (const [i, pts] of ['24,7 41,16 24,25 7,16', '7,16 24,25 24,43 7,34', '41,16 24,25 24,43 41,34'].entries()) {
    const p = document.createElementNS(ns, 'polygon')
    p.setAttribute('points', pts)
    p.setAttribute('class', 'f' + i)
    s.append(p)
  }
  e.append(s)
  return e
}
const profileIcon = (p, cls = 'pic') => pic(p.icon && `/profile/${p.id}/${p.icon}`, cls, () => cube(p.id, cls))
const contentIcon = (x, cls = 'pic') => pic(x.icon, cls, () => cube(x.title || x.name || x.file || '?', cls))
function banner(p, cls = 'banner') {
  const e = h('div.' + cls, { 'aria-hidden': 'true' })
  e.style.setProperty('--h', hue(p.id))
  if (p.banner) e.style.backgroundImage = `url("/profile/${p.id}/${encodeURIComponent(p.banner)}")`
  else e.classList.add('blocks')
  return e
}
/** Draws the face from a skin texture. */
function face(url, px = 32) {
  const c = h('canvas.face', { width: 8, height: 8, 'aria-hidden': 'true', style: { width: px + 'px', height: px + 'px' } }), g = c.getContext('2d')
  g.fillStyle = '#8c6b52'
  g.fillRect(0, 0, 8, 8)
  const src = skinUrl(url)
  if (src) {
    const i = new Image()
    i.onload = () => { g.drawImage(i, 8, 8, 8, 8, 0, 0, 8, 8); g.drawImage(i, 40, 8, 8, 8, 0, 0, 8, 8) }
    i.src = src
  }
  return c
}
/** Mojang textures are loaded through the launcher. */
const skinUrl = u => !u ? '' : u.startsWith('/') ? u : '/texture/' + (u.split('/').pop() || '')

// ── Safe rich text ─────────────────────────────────────────────────────────

const escapeHtml = s => s.replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]))
/** Small Markdown subset used by mod pages. The result is always cleaned afterwards. */
function markdown(src) {
  const code = []
  const keep = s => `\u0001${code.push(s) - 1}\u0001`
  src = String(src || '').replace(/\r/g, '').replace(/```[^\n]*\n([\s\S]*?)```/g, (_, c) => '\n' + keep(`<pre>${escapeHtml(c)}</pre>`) + '\n').replace(/`([^`\n]+)`/g, (_, c) => keep(`<code>${escapeHtml(c)}</code>`))
  const inline = s => s
    .replace(/!\[([^\]]*)\]\(\s*<?([^\s)>]+)>?[^)]*\)/g, (_, a, u) => `<img alt="${escapeHtml(a)}" src="${escapeHtml(u)}">`)
    .replace(/\[((?:[^[\]]|\[[^\]]*\])*)\]\(\s*<?([^\s)>]+)>?[^)]*\)/g, (_, t, u) => `<a href="${escapeHtml(u)}">${t}</a>`)
    .replace(/(^|[\s(])(https?:\/\/[^\s<>")]+)/g, (_, b, u) => `${b}<a href="${u}">${u}</a>`)
    .replace(/\*\*(.+?)\*\*|__(.+?)__/g, (_, a, b) => `<b>${a || b}</b>`).replace(/(^|[^\w*])\*([^*\n]+)\*(?!\w)/g, '$1<i>$2</i>').replace(/(^|[^\w_])_([^_\n]+)_(?!\w)/g, '$1<i>$2</i>').replace(/~~(.+?)~~/g, '<s>$1</s>')
  const out = [], lines = src.split('\n')
  let para = []
  const flush = () => { if (para.length) out.push(`<p>${inline(para.join('\n')).replace(/ {2}\n|\\\n/g, '<br>')}</p>`); para = [] }
  for (let i = 0; i < lines.length; i++) {
    const l = lines[i], t = l.trim()
    let m
    if (!t) flush()
    else if ((m = t.match(/^(#{1,6})\s*(.+?)#*$/))) { flush(); out.push(`<h${m[1].length}>${inline(m[2])}</h${m[1].length}>`) }
    else if (/^([-*_])(\s*\1){2,}$/.test(t)) { flush(); out.push('<hr>') }
    else if (/^\u0001\d+\u0001$/.test(t)) { flush(); out.push(t) }
    else if (/^([-*+]|\d+[.)])\s+/.test(t)) {
      flush()
      const items = []
      for (; i < lines.length && lines[i].trim(); i++) {
        const x = lines[i].match(/^(\s*)([-*+]|\d+[.)])\s+(.*)/)
        if (x) items.push([x[1].replace(/\t/g, '    ').length, x[3], /\d/.test(x[2])])
        else if (items.length) items[items.length - 1][1] += ' ' + lines[i].trim()
      }
      i--
      const list = (from, depth) => {
        const tag = items[from][2] ? 'ol' : 'ul'
        let s = `<${tag}>`, k = from
        while (k < items.length && items[k][0] >= depth) {
          s += `<li>${inline(items[k][1])}`
          if (items[k + 1] && items[k + 1][0] > items[k][0]) { const r = list(k + 1, items[k + 1][0]); s += r[0]; k = r[1] } else k++
          s += '</li>'
        }
        return [s + `</${tag}>`, k]
      }
      for (let k = 0; k < items.length;) { const r = list(k, items[k][0]); out.push(r[0]); k = r[1] }
    } else if (t.startsWith('>')) {
      flush()
      const q = []
      for (; i < lines.length && lines[i].trim().startsWith('>'); i++) q.push(lines[i].trim().replace(/^>\s?/, ''))
      i--
      out.push(`<blockquote>${markdown(q.join('\n'))}</blockquote>`)
    } else if (t.includes('|') && /^\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?$/.test((lines[i + 1] || '').trim())) {
      flush()
      const cells = s => s.trim().replace(/^\||\|$/g, '').split('|').map(c => inline(c.trim()))
      let s = `<table><tr>${cells(t).map(c => `<th>${c}</th>`).join('')}</tr>`
      for (i += 2; i < lines.length && lines[i].includes('|'); i++) s += `<tr>${cells(lines[i]).map(c => `<td>${c}</td>`).join('')}</tr>`
      i--
      out.push(s + '</table>')
    } else para.push(l)
  }
  flush()
  return out.join('\n').replace(/\u0001(\d+)\u0001/g, (_, n) => code[n])
}
const ALLOWED = new Set('A B I S U P H1 H2 H3 H4 H5 H6 UL OL LI CODE PRE BLOCKQUOTE IMG BR HR TABLE THEAD TBODY TR TD TH DIV SPAN STRONG EM CENTER DETAILS SUMMARY SUB SUP DEL KBD'.split(' '))
/** Rebuilds foreign HTML from an allowlist: no scripts, styles, frames, forms or event handlers survive. */
function rich(text, format) {
  const doc = new DOMParser().parseFromString(format === 'html' ? String(text || '') : markdown(text), 'text/html')
  const clean = from => {
    const out = document.createDocumentFragment()
    for (const n of from.childNodes) {
      if (n.nodeType === 3) { out.append(n.data); continue }
      if (n.nodeType !== 1 || /^(SCRIPT|STYLE|TEMPLATE|SVG|MATH|NOSCRIPT)$/i.test(n.tagName)) continue
      if (n.tagName === 'IFRAME') {
        const v = (n.getAttribute('src') || '').match(/youtube(?:-nocookie)?\.com\/embed\/([\w-]+)/)
        if (v) out.append(btn('Watch the video', () => openUrl('https://www.youtube.com/watch?v=' + v[1]), 'play'))
        continue
      }
      const kids = clean(n)
      if (!ALLOWED.has(n.tagName)) { out.append(kids); continue }
      const e = document.createElement(n.tagName)
      if (n.tagName === 'IMG') {
        const src = (n.getAttribute('src') || '').replace(/^http:/, 'https:')
        if (!src.startsWith('https://')) continue
        Object.assign(e, { src, alt: n.getAttribute('alt') || '', loading: 'lazy', referrerPolicy: 'no-referrer' })
        const w = parseInt(n.getAttribute('width'))
        if (w > 0 && !(n.getAttribute('width') || '').includes('%')) e.width = Math.min(w, 1000)
        e.onerror = () => e.remove()
      } else if (n.tagName === 'A') {
        const href = n.getAttribute('href') || ''
        if (/^https?:\/\//i.test(href)) { e.href = href; e.title = href }
      }
      e.append(kids)
      out.append(e)
    }
    return out
  }
  return h('div.rich', clean(doc.body))
}
const openUrl = url => call('open.url', { url })
document.addEventListener('click', e => {
  const a = e.target.closest('a[href]')
  if (a) { e.preventDefault(); openUrl(a.href) }
})
document.addEventListener('contextmenu', e => { if (!e.target.closest('input,textarea,.selectable')) e.preventDefault() })

// ── Messages and dialogs ───────────────────────────────────────────────────

const notes = store.get('notes', [])
function toast(text, kind = 'info', action, stay) {
  const e = h('div.toast.glass.' + kind, ico({ error: 'warn', ok: 'check' }[kind] || 'info'), h('p', String(text)), action && h('button.btn.small', { onclick: () => { close(); action.run() } }, action.label), iconBtn('x', 'Dismiss', () => close()))
  let t
  const close = () => { clearTimeout(t); leave(e) }
  $('#toasts').append(e)
  if ($('#toasts').children.length > 4) $('#toasts').firstChild.remove()
  if (!stay) t = setTimeout(close, kind === 'error' ? 9000 : 4500)
  notes.unshift({ text: String(text), kind, at: Math.floor(Date.now() / 1000), seen: false })
  notes.length = Math.min(notes.length, 60)
  store.set('notes', notes)
  fire('notes')
  return { e, close }
}

let modalDepth = 0
/** Buttons: [{label, run, kind, keep}]. `run` may return false to keep the dialog open. */
function modal(title, body, buttons = [], opts = {}) {
  const before = document.activeElement
  let done = false
  const close = () => {
    if (done) return
    done = true
    modalDepth--
    leave(d)
    before?.focus?.()
    opts.onclose?.()
  }
  const foot = buttons.map(b => {
    const e = btn(b.label, async () => {
      e.disabled = true
      const r = await b.run?.()
      e.disabled = false
      if (r !== false) close()
    }, b.icon, b.kind || '')
    return e
  })
  const box = h('div.dialog.glass' + (opts.wide ? '.wide' : ''), { role: 'dialog', 'aria-modal': 'true', 'aria-label': title }, h('header', h('h2', title), iconBtn('x', 'Close', () => close())), h('div.body', body), foot.length > 0 && h('footer', foot))
  const d = h('div.veil' + (opts.drawer ? '.drawer' : ''), { onmousedown: e => { if (e.target === d) close() } }, box)
  d.addEventListener('keydown', e => {
    if (e.key === 'Escape') { e.stopPropagation(); close() }
    if (e.key === 'Enter' && e.target.matches('input') && foot.length) { e.preventDefault(); foot[foot.length - 1].click() }
    if (e.key !== 'Tab') return
    const f = [...box.querySelectorAll('button,input,select,textarea,a[href],[tabindex="0"]')].filter(x => !x.disabled && x.offsetParent)
    if (!f.length) return
    const edge = e.shiftKey ? f[0] : f[f.length - 1]
    if (document.activeElement === edge) { e.preventDefault(); (e.shiftKey ? f[f.length - 1] : f[0]).focus() }
  })
  document.body.append(d)
  modalDepth++
  ;(box.querySelector('[autofocus],.body input:not([type=checkbox]),footer .primary,footer .danger') || box.querySelector('button')).focus()
  return { close, box }
}
const ask = (title, text, yes = 'Continue', kind = 'primary') => new Promise(r => {
  let answer = false
  modal(title, h('p', text), [{ label: 'Cancel' }, { label: yes, kind, run: () => { answer = true } }], { onclose: () => r(answer) })
})
const prompt = (title, value = '', label = 'Name', yes = 'Save') => new Promise(r => {
  const i = h('input', { value, autofocus: true, maxLength: 80 })
  let answer
  modal(title, h('label.field', label, i), [{ label: 'Cancel' }, { label: yes, kind: 'primary', run: () => { answer = i.value.trim(); if (!answer) return false } }], { onclose: () => r(answer) })
  i.select()
})

let menuOpen
function menu(anchor, items) {
  menuOpen?.()
  // A right click passes its event, so the menu opens at the pointer.
  const at = anchor.clientX != null && anchor.type === 'contextmenu' ? anchor : null
  const r = at ? new DOMRect(at.clientX - 4, at.clientY - 4, 0, 0) : anchor.getBoundingClientRect()
  const m = h('div.menu.glass', { role: 'menu' }, items.filter(Boolean).map((i, n) => i === '-' ? h('hr') : i.title ? h('small.mtitle', i.title) : h('button' + (i.danger ? '.danger' : ''), { role: 'menuitem', style: { '--i': n }, onclick: () => { close(); i.run() } }, ico(i.icon || 'next', 17), i.label)))
  document.body.append(m)
  const b = m.getBoundingClientRect(), up = r.bottom + b.height + 8 > innerHeight && r.top > b.height
  m.style.left = Math.max(8, Math.min(at ? r.left : r.right - b.width, innerWidth - b.width - 8)) + 'px'
  m.style.top = (up ? r.top - b.height - 6 : Math.min(r.bottom + 6, innerHeight - b.height - 8)) + 'px'
  m.style.transformOrigin = `${up ? 'bottom' : 'top'} ${at ? 'left' : 'right'}`
  const outside = e => { if (!m.contains(e.target)) close() }
  const keys = e => {
    const all = [...m.querySelectorAll('button')], at = all.indexOf(document.activeElement)
    if (e.key === 'Escape') { e.stopPropagation(); close(); anchor.focus?.() }
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); all[(at + (e.key === 'ArrowDown' ? 1 : -1) + all.length) % all.length].focus() }
  }
  const close = () => { leave(m); removeEventListener('mousedown', outside, true); m.removeEventListener('keydown', keys); menuOpen = null }
  addEventListener('mousedown', outside, true)
  m.addEventListener('keydown', keys)
  menuOpen = close
  m.querySelector('button')?.focus()
}

// ── Form controls ──────────────────────────────────────────────────────────

const toggle = (value, change, label) => h('button.switch', { role: 'switch', 'aria-checked': String(!!value), 'aria-label': label, onclick: e => { const b = e.currentTarget, v = b.getAttribute('aria-checked') !== 'true'; b.setAttribute('aria-checked', String(v)); change(v) } }, h('i'))
/** A drop-down list with the look and motion of the launcher. Works like a native one from the keyboard. */
const select = (options, value, change, label) => {
  const all = options.map(o => Array.isArray(o) ? [String(o[0]), o[1]] : [String(o), String(o)]), text = h('span')
  let cur = String(value), box = null, at = 0, typed = '', last = 0
  const s = h('button.dd', { role: 'combobox', 'aria-haspopup': 'listbox', 'aria-expanded': 'false', 'aria-label': label, onclick: () => box ? close() : open() }, text, ico('downs', 15))
  const draw = () => { text.textContent = (all.find(o => o[0] === cur) || all[0] || ['', ''])[1] }
  const pick = v => { close(); if (v === cur) return; cur = v; draw(); change?.(cur) }
  const mark = i => {
    at = Math.max(0, Math.min(all.length - 1, i))
    ;[...box.children].forEach((e, k) => { e.classList.toggle('at', k === at); if (k === at) e.scrollIntoView({ block: 'nearest' }) })
  }
  const outside = e => { if (!box.contains(e.target) && !s.contains(e.target)) close() }
  const close = () => { if (!box) return; leave(box); box = null; s.setAttribute('aria-expanded', 'false'); removeEventListener('mousedown', outside, true); removeEventListener('scroll', gone, true) }
  const gone = e => { if (!box.contains(e.target)) close() }
  const open = () => {
    box = h('div.menu.glass.ddlist', { role: 'listbox', 'aria-label': label }, all.map(([v, t], i) => h('button', { role: 'option', tabIndex: -1, 'aria-selected': String(v === cur), onmousemove: () => at !== i && mark(i), onclick: () => pick(v) }, h('span', t), v === cur && ico('check', 15))))
    document.body.append(box)
    const r = s.getBoundingClientRect(), b = box.getBoundingClientRect(), up = r.bottom + b.height + 8 > innerHeight && r.top > innerHeight - r.bottom
    Object.assign(box.style, { minWidth: r.width + 'px', left: Math.max(8, Math.min(r.left, innerWidth - Math.max(b.width, r.width) - 8)) + 'px', transformOrigin: up ? 'bottom' : 'top' })
    box.style.maxHeight = Math.min(340, (up ? r.top : innerHeight - r.bottom) - 14) + 'px'
    box.style.top = (up ? r.top - Math.min(b.height, parseFloat(box.style.maxHeight)) - 5 : r.bottom + 5) + 'px'
    s.setAttribute('aria-expanded', 'true')
    mark(all.findIndex(o => o[0] === cur))
    addEventListener('mousedown', outside, true); addEventListener('scroll', gone, true)
  }
  s.addEventListener('blur', () => setTimeout(() => { if (box && !box.contains(document.activeElement)) close() }))
  s.addEventListener('keydown', e => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault()
      const d = e.key === 'ArrowDown' ? 1 : -1
      if (box) mark(at + d)
      else { const o = all[all.findIndex(o => o[0] === cur) + d]; if (o) pick(o[0]) }
    } else if (box && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); pick(all[at][0]) } else if (box && e.key === 'Escape') { e.stopPropagation(); close() } else if (e.key === 'Home' && box) mark(0)
    else if (e.key === 'End' && box) mark(all.length - 1)
    else if (e.key.length === 1 && !e.ctrlKey) {
      typed = e.timeStamp - last > 700 ? e.key : typed + e.key
      last = e.timeStamp
      const i = all.findIndex(o => o[1].toLowerCase().startsWith(typed.toLowerCase()))
      if (i >= 0) box ? mark(i) : pick(all[i][0])
    }
  })
  draw()
  Object.defineProperty(s, 'value', { get: () => cur, set: v => { cur = String(v); draw() } })
  s.add = (...o) => { all.push(...o); draw() }
  return s
}
const segmented = (options, value, change, label) => {
  const thumb = h('i'), g = h('div.seg', { role: 'group', 'aria-label': label }, thumb, options.map(([v, t]) => h('button', { 'aria-pressed': String(v === value), title: t.nodeType ? cap(String(v)) : null, 'aria-label': t.nodeType ? cap(String(v)) : null, onclick: e => { g.querySelectorAll('button').forEach(b => b.setAttribute('aria-pressed', 'false')); e.currentTarget.setAttribute('aria-pressed', 'true'); g.place(); change(v) } }, t)))
  g.place = () => { const b = g.querySelector('[aria-pressed=true]'); if (b?.offsetWidth) { thumb.style.width = b.offsetWidth + 'px'; thumb.style.transform = `translateX(${b.offsetLeft - thumb.offsetLeft}px)` } else thumb.style.width = 0 }
  new MutationObserver(g.place).observe(g, { attributes: true, subtree: true, attributeFilter: ['aria-pressed'] })
  requestAnimationFrame(g.place)
  return g
}
const searchBox = (value, change, label = 'Search') => {
  const i = h('input', { value, placeholder: label, 'aria-label': label, spellcheck: false, oninput: debounce(() => change(i.value), 180) })
  return h('div.search', ico('search', 17), i)
}
const row = (title, text, control) => h('div.row', h('div', h('b', title), text && h('small', text)), control)
const empty = (icon, title, text, ...actions) => h('div.empty', ico(icon, 34), h('h3', title), h('p', text), actions.length > 0 && h('div.acts', actions))
const loading = (n = 6, cls = 'skel') => h('div.skels', Array.from({ length: n }, () => h('div.' + cls)))
/** Shows a skeleton until the promise is ready, then the result or a retry button. */
function later(load, render, skeleton = loading()) {
  const box = h('div.later', skeleton), here = visit
  const run = async () => {
    fill(box, skeleton)
    try {
      const v = await load()
      if (here === visit || modalDepth) fill(box, render(v))
    } catch (e) {
      if (here === visit || modalDepth) fill(box, empty('warn', 'This could not be loaded', e.message, btn('Try again', run, 'refresh')))
    }
  }
  run()
  return Object.assign(box, { reload: run })
}

/** Renders only the visible rows, so thousands of entries stay fast. */
function vlist(height, render, cls = '') {
  const pad = h('div.pad'), box = h('div.vlist.glassy' + (cls && '.' + cls), { tabIndex: 0 }, pad)
  let items = [], rows = new Map(), queued = false
  const draw = () => {
    queued = false
    const from = Math.max(0, Math.floor(box.scrollTop / height) - 6), to = Math.min(items.length, Math.ceil((box.scrollTop + box.clientHeight) / height) + 6)
    for (const [i, e] of rows) if (i < from || i >= to) { e.remove(); rows.delete(i) }
    for (let i = from; i < to; i++) {
      if (rows.has(i)) continue
      const e = render(items[i], i)
      e.style.transform = `translateY(${i * height}px)`
      e.style.height = height + 'px'
      e.classList.add('vrow')
      rows.set(i, e)
      pad.append(e)
    }
  }
  const later = () => { if (!queued) { queued = true; requestAnimationFrame(draw) } }
  box.addEventListener('scroll', later, { passive: true })
  const size = new ResizeObserver(later)
  size.observe(box)
  leaving.push(() => size.disconnect())
  return Object.assign(box, {
    /** append=true keeps existing rows, used by the live console. */
    set(list, append) {
      items = list
      pad.style.height = list.length * height + 'px'
      if (!append) { rows.forEach(e => e.remove()); rows.clear() }
      later()
    },
    bottom: () => { box.scrollTop = box.scrollHeight }
  })
}

// ── Navigation ─────────────────────────────────────────────────────────────

const pages = {}
let shownPage = '', leaving = [], visit = 0, trail = [], here = ['home']
const NAV = [['home', 'Home', 'home'], ['library', 'Library', 'library'], ['discover', 'Discover', 'discover'], ['modpacks', 'Modpacks', 'packs'], ['performance', 'Performance', 'gauge'], ['accounts', 'Accounts', 'user'], ['downloads', 'Downloads', 'down'], ['settings', 'Settings', 'gear']]

function go(...to) {
  if (JSON.stringify(to) !== JSON.stringify(here)) trail.push(here)
  if (trail.length > 50) trail.shift()
  show(to)
}
const goBack = () => trail.length ? show(trail.pop()) : show(['home'])
/** Draws the current page again without animation, keeping the scroll position. */
const refresh = () => { const y = $('#main').scrollTop; show(here, true); $('#main').scrollTop = y }
function show(to, still) {
  menuOpen?.()
  leaving.splice(0).forEach(f => f())
  here = to
  visit++
  const [name, ...args] = to
  const page = h('div.page.' + name + (still ? '' : '.enter')), at = n => NAV.findIndex(x => x[0] === n)
  // Pages come from the side they lie on in the navigation.
  if (at(name) >= 0 && at(shownPage) >= 0) page.style.setProperty('--from', Math.sign(at(name) - at(shownPage)))
  shownPage = name
  try { fill(page, pages[name](...args)) } catch (e) { console.error(e); fill(page, empty('warn', 'This page could not be opened', String(e.message || e))) }
  fill($('#main'), page)
  if (!still) $('#main').scrollTop = 0
  const tab = { profile: 'library', project: 'discover', changelog: 'settings' }[name] || name
  document.querySelectorAll('#nav button').forEach(b => b.dataset.to === tab ? b.setAttribute('aria-current', 'page') : b.removeAttribute('aria-current'))
  glide()
}
const glide = () => { const b = $('#nav [aria-current]'); if (b) $('#nav .glide').style.setProperty('--at', b.offsetTop) }

// ── Settings and theme ─────────────────────────────────────────────────────

let pending = {}
const flush = debounce(async () => {
  const patch = pending
  pending = {}
  const s = await call('settings.set', patch)
  if (s) S.settings = { ...s, ...pending }
}, 250)
function set(patch) {
  Object.assign(S.settings, patch)
  Object.assign(pending, patch)
  applyTheme()
  flush()
}
function applyTheme() {
  const s = S.settings, r = document.documentElement, dark = s.theme === 'system' ? matchMedia('(prefers-color-scheme: dark)').matches : s.theme !== 'light'
  r.dataset.theme = dark ? 'dark' : 'light'
  // The white accent turns black in the light theme.
  const accent = s.accent === '#f5f5f5' && !dark ? '#1b1b1b' : s.accent
  r.style.setProperty('--accent', accent)
  const [R, G, B] = [1, 3, 5].map(i => parseInt(accent.slice(i, i + 2), 16) || 0)
  r.style.setProperty('--on-accent', R * .299 + G * .587 + B * .114 > 150 ? '#0a0a0a' : '#fff')
  r.classList.toggle('still', !s.animations || !!S.safe)
  r.classList.toggle('calm', s.reducedMotion || matchMedia('(prefers-reduced-motion: reduce)').matches)
  r.classList.toggle('plain', !s.background)
  r.classList.toggle('frost', !!s.experimentalGlass)
  r.classList.toggle('papered', !!s.wallpaper)
  r.style.setProperty('--paper', s.wallpaper ? `url("/wallpaper/${encodeURIComponent(s.wallpaper)}")` : 'none')
  r.style.setProperty('--dimming', (s.wallpaperDim ?? 55) + '%')
  motion(s, r)
}

// ── Motion ─────────────────────────────────────────────────────────────────

/** A damped spring as a CSS easing. With a frame limit the curve moves in steps, so nothing is redrawn more often. */
function spring(ms, fps, bounce) {
  const at = t => t >= 1 ? 1 : 1 - Math.exp(-6.2 * t) * (Math.cos(bounce * t) + 6.2 / Math.max(bounce, 1) * Math.sin(bounce * t) * (bounce > 1 ? 1 : 0) + (bounce > 1 ? 0 : 6.2 * t))
  const steps = Math.max(2, Math.round(fps ? ms / 1000 * fps : 28)), out = []
  for (let i = 0; i <= steps; i++) {
    const v = at(i / steps).toFixed(4), p = (i / steps * 100).toFixed(2) + '%'
    if (fps && i) out.push(`${at((i - 1) / steps).toFixed(4)} ${p}`)
    out.push(`${v} ${p}`)
  }
  return `linear(${out.join(',')})`
}
let motionKey
function motion(s, r) {
  const speed = Math.max(.25, s.animSpeed || 1), fps = s.maxFps || 0, key = speed + '|' + fps
  if (key === motionKey) return
  motionKey = key
  for (const [name, ms, bounce] of [['fast', 170, 0], ['mid', 340, 4.2], ['slow', 520, 3.4]]) {
    r.style.setProperty('--' + name, ms / speed + 'ms')
    r.style.setProperty(`--${name}-ease`, spring(ms / speed, fps, bounce))
  }
}
const moving = () => S.settings.animations && !S.safe && !document.documentElement.classList.contains('calm') && !document.hidden
/** Removes an element after its leaving animation. It takes no clicks meanwhile, so nothing waits for it. */
function leave(e) {
  if (!S.settings.animations) return e.remove()
  e.classList.add('out')
  e.inert = true
  setTimeout(() => e.remove(), 190 / Math.max(.25, S.settings.animSpeed || 1))
}
/** Calls `f(time)` for every frame until it returns false or the page is left. Respects the FPS limit and rests in the background. */
function frames(f, keep) {
  let id = 0, last = -1e9, dead = false
  const tick = t => {
    if (dead) return
    id = requestAnimationFrame(tick)
    const cap = S.settings.maxFps
    if (cap && t - last < 1000 / cap - 1.5) return
    last = t
    if (f(t) === false) stop()
  }
  const stop = () => { dead = true; cancelAnimationFrame(id) }
  id = requestAnimationFrame(tick)
  if (!keep) leaving.push(stop)
  return stop
}
/** Lets children glide to their new places after `change`. Only what is on screen moves. */
function reflow(box, change) {
  if (!moving()) return change()
  const seen = e => { const r = e.getBoundingClientRect(); return r.bottom > 0 && r.top < innerHeight && r.width ? r : null }
  const before = new Map([...box.children].slice(0, 400).map(e => [e.dataset.key, seen(e)]))
  change()
  const opt = { duration: 340 / Math.max(.25, S.settings.animSpeed || 1), easing: getComputedStyle(document.documentElement).getPropertyValue('--mid-ease') || 'ease-out' }
  for (const e of [...box.children].slice(0, 400)) {
    const now = seen(e), old = before.get(e.dataset.key)
    if (!now) continue
    if (old) { const x = old.left - now.left, y = old.top - now.top; if (x || y) e.animate([{ transform: `translate(${x}px, ${y}px)` }, { transform: 'none' }], opt) } else e.animate([{ opacity: 0, transform: 'scale(.96)' }, { opacity: 1, transform: 'none' }], opt)
  }
}
// A soft reflection follows the pointer over glass surfaces.
{
  let ev, queued = false
  const SURFACE = '.pcard,.hit,.preset,.tile,.found-profile,.qp'
  addEventListener('pointermove', e => {
    ev = e
    if (queued || !moving()) return
    queued = true
    requestAnimationFrame(() => {
      queued = false
      const c = ev.target.closest?.(SURFACE)
      if (!c) return
      const r = c.getBoundingClientRect()
      c.style.setProperty('--x', ev.clientX - r.left + 'px')
      c.style.setProperty('--y', ev.clientY - r.top + 'px')
    })
  }, { passive: true })
}

// ── Graphs ─────────────────────────────────────────────────────────────────

/** A small line graph that glides to every new sample. Draws only while its values move. */
function graph(max, points = 60, two) {
  const c = h('canvas.graph', { 'aria-hidden': 'true' }), g = c.getContext('2d')
  let a = [], b = [], at = 0, stop
  const line = (l, shift, top, fill) => {
    const w = c.width, H = c.height, step = w / (points - 1), x = i => w - (l.length - 1 - i) * step + shift * step, y = v => H - 2 - Math.min(1, v / top) * (H - 6)
    if (l.length < 2) return
    g.beginPath()
    g.moveTo(x(0), y(l[0]))
    for (let i = 1; i < l.length; i++) { const m = (x(i - 1) + x(i)) / 2; g.bezierCurveTo(m, y(l[i - 1]), m, y(l[i]), x(i), y(l[i])) }
    g.stroke()
    if (!fill) return
    g.lineTo(x(l.length - 1), H); g.lineTo(x(0), H); g.closePath(); g.fill()
  }
  const draw = shift => {
    const r = devicePixelRatio, w = Math.round(c.clientWidth * r), H = Math.round(c.clientHeight * r)
    if (!w) return
    if (c.width !== w || c.height !== H) { c.width = w; c.height = H }
    const css = getComputedStyle(c), ink = css.color, top = max || Math.max(1, ...a, ...b) * 1.15
    g.clearRect(0, 0, w, H)
    g.lineWidth = 1.6 * r; g.lineJoin = 'round'
    const f = g.createLinearGradient(0, 0, 0, H)
    f.addColorStop(0, `color-mix(in srgb, ${ink} 26%, transparent)`); f.addColorStop(1, 'transparent')
    g.strokeStyle = ink; g.fillStyle = f; g.setLineDash([])
    line(a, shift, top, true)
    if (two) { g.setLineDash([4 * r, 3 * r]); g.globalAlpha = .6; line(b, shift, top); g.globalAlpha = 1 }
  }
  return Object.assign(c, {
    load(x, y = []) { a = x.slice(-points - 1); b = y.slice(-points - 1); requestAnimationFrame(() => draw(0)) },
    push(v, w) {
      a.push(v || 0); if (two) b.push(w || 0)
      if (a.length > points + 1) { a.shift(); b.shift() }
      stop?.()
      if (!moving()) return draw(0)
      at = performance.now()
      stop = frames(t => { const k = Math.min(1, (t - at) / 420); draw(Math.pow(1 - k, 3)); return k < 1 })
    }
  })
}

