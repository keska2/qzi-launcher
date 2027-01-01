import { DurableObject } from 'cloudflare:workers'

// Remembers who is playing through QZI Launcher right now. It knows only a shortened hash of the Minecraft id:
// no names, no servers, no addresses. An entry disappears four minutes after the last sign of life.
const ALIVE = 240_000, REFRESH = 80_000, MOST = 5000
const HEX = /^[0-9a-f]{16}$/

const text = (body, status = 200) => new Response(body, { status, headers: { 'content-type': 'text/plain', 'cache-control': 'no-store' } })

export class Online extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env)
    this.sql = ctx.storage.sql
    this.sql.exec('CREATE TABLE IF NOT EXISTS online (id TEXT PRIMARY KEY, key TEXT NOT NULL, seen INTEGER NOT NULL) WITHOUT ROWID')
    this.all = new Map([...this.sql.exec('SELECT id, key, seen FROM online')].map(r => [r.id, r]))
  }

  /** Signs in or out and returns everybody who is online as one long text, 16 characters each. */
  hello(id, key, leave) {
    const now = Date.now()
    for (const r of this.all.values()) if (now - r.seen > ALIVE) this.drop(r.id)
    const old = this.all.get(id)
    // While somebody is online, only the same game can change the entry.
    if (!old || old.key === key) {
      if (leave) { if (old) this.drop(id) }
      else if (old ? now - old.seen > REFRESH : this.all.size < MOST) {
        this.all.set(id, { id, key, seen: now })
        this.sql.exec('INSERT OR REPLACE INTO online VALUES (?, ?, ?)', id, key, now)
      }
    }
    return [...this.all.keys()].join('')
  }

  drop(id) {
    this.all.delete(id)
    this.sql.exec('DELETE FROM online WHERE id = ?', id)
  }
}

export default {
  async fetch(request, env) {
    if (request.method !== 'POST') return text('QZI Launcher: who is playing\n', request.method === 'GET' ? 200 : 405)
    const body = await request.text()
    const [id, key, last] = body.length < 64 ? body.split(' ') : []
    if (!HEX.test(id) || !HEX.test(key) || (last !== undefined && last !== 'leave')) return text('bad request', 400)
    return text(await env.ONLINE.get(env.ONLINE.idFromName('all')).hello(id, key, last === 'leave'))
  },
}
