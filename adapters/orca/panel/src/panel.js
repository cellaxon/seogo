// What a person sees and clicks. The people, the rooms and every sentence come from
// seogo through the worker (worker.mjs); nothing of them is in this file. Texts are
// only ever set as text, never as HTML.
const VERSION = 1
const MANY = 9
const FACES = 40
const STALE = 60 * 1000

const el = (id) => document.getElementById(id)
const request = (name, input = {}) => orca.plugin.request(name, input, { timeoutMs: 110 * 1000 })

let shown = null
let room = ''
let labels = {}
let loadedAt = 0
let busy = false
/** Pictures by the number of the person: an address, or false when there is none. */
const faces = new Map()

/** The words that the page came with, for when seogo gives none. */
const own = JSON.parse(document.documentElement.dataset.words || '{}')
const word = (k) => labels[k] ?? own[k] ?? ''

/** The one place for messages. `offers`: [title, what it does]. */
function say(text, kind = '', offers = []) {
  const box = el('say')
  box.className = kind
  box.replaceChildren(text)
  if (offers.length) {
    const row = document.createElement('div')
    for (const [title, go] of offers) {
      const b = document.createElement('button')
      b.type = 'button'
      b.className = 'small'
      b.textContent = title
      b.addEventListener('click', go)
      row.append(b)
    }
    box.append(row)
  }
  box.hidden = !text
}

/** What an answer without the thing that was asked for means. */
function trouble(a) {
  if (a?.v !== undefined && a.v !== VERSION) return word('other-version')
  if (a?.state === 'old_seogo') return word('old-seogo')
  if (a?.state === 'no_seogo') return word('no-seogo')
  if (a?.state === 'unknown') return a.text || word('unknown')
  return a?.text || word('failed')
}

async function asked(name, input) {
  try {
    return await request(name, input)
  } catch {
    // it may have been sent before the time was over
    return { v: VERSION, state: name === 'call' ? 'unknown' : 'failed', text: '' }
  }
}

const place = (id) => shown.rooms.find((r) => r.id === id)

async function load() {
  if (busy) return
  busy = true
  el('refresh').disabled = true
  if (!shown) say(word('loading'))
  const a = await asked('show')
  busy = false
  el('refresh').disabled = false
  if (a?.v !== VERSION || !Array.isArray(a.people)) {
    say(trouble(a), 'bad', [[word('retry'), load]])
    return
  }
  loadedAt = Date.now()
  shown = a
  labels = a.labels ?? {}
  document.documentElement.lang = a.lang
  const known = [room, a.last, a.home].find((id) => id && place(id))
  room = known ?? a.rooms[0]?.id ?? ''
  faces.clear()
  frame()
  hint()
  draw()
}

function frame() {
  if (shown.title) el('title').textContent = shown.title
  el('refresh').title = word('refresh')
  el('refresh').setAttribute('aria-label', word('refresh'))
  el('open').textContent = word('open')
  const pick = el('room')
  pick.setAttribute('aria-label', word('room'))
  pick.replaceChildren(
    ...shown.rooms.map((r) => {
      const o = document.createElement('option')
      o.value = r.id
      const note = r.chats === 0 ? word('no-chat') : r.chats > 1 ? word('many-chats') : ''
      o.textContent = note ? `${r.name} (${note})` : r.name
      return o
    })
  )
  pick.value = room
  pick.disabled = shown.rooms.length < 2
  el('places').hidden = shown.rooms.length === 0
  el('search').placeholder = word('search')
  el('search').setAttribute('aria-label', word('search'))
  el('search').hidden = shown.people.length < MANY
  el('all').lastElementChild.textContent = word('everybody')
  el('all').hidden = shown.rooms.length === 0 || shown.people.every((p) => place(room)?.people.includes(p.id))
}

/** What a click does, while there is nothing else to say; below what seogo said about everything. */
function hint() {
  const notes = shown.notes ?? []
  const does = shown.people.length ? (place(room)?.hint ?? '') : ''
  say([...notes, does].filter(Boolean).join('\n'), notes.length ? 'bad' : '')
}

function draw() {
  const here = new Set(shown.rooms.length ? (place(room)?.people ?? []) : shown.people.map((p) => p.id))
  const text = el('search').value.trim().toLocaleLowerCase()
  const fits = (p) => !text || `${p.name} ${p.line} ${p.id}`.toLocaleLowerCase().includes(text)
  const inside = shown.people.filter((p) => here.has(p.id) && fits(p))
  const wide = el('everybody').checked || text
  const others = wide ? shown.people.filter((p) => !here.has(p.id) && fits(p)) : []
  const parts = [...groups(inside, false), ...groups(others, true, Boolean(text) || shown.people.length <= 40)]
  if (!parts.length && shown.people.length) {
    const p = document.createElement('p')
    p.textContent = word(text ? 'none-found' : 'nobody-here')
    parts.push(p)
  }
  el('people').replaceChildren(...parts)
  look()
}

/** The people under the names of their groups; without names when there is only one group. */
function groups(people, away, open = true) {
  if (!people.length) return []
  const by = new Map()
  for (const p of people) by.set(p.group, [...(by.get(p.group) ?? []), p])
  // those who are in the chosen room are one list
  if (!away) return people.map((p) => row(p, away))
  return [...by].map(([name, list]) => {
    const d = document.createElement('details')
    d.open = open
    const s = document.createElement('summary')
    const h = document.createElement('h2')
    h.textContent = `${name || word('others')} (${list.length})`
    s.append(h)
    d.append(s, ...list.map((p) => row(p, away)))
    d.addEventListener('toggle', look)
    return d
  })
}

function row(p, away) {
  const b = document.createElement('button')
  b.type = 'button'
  b.className = away ? 'person away' : 'person'
  b.dataset.id = p.id
  const face = document.createElement('span')
  face.className = 'face'
  face.setAttribute('aria-hidden', 'true')
  picture(face, p)
  const about = document.createElement('span')
  const name = document.createElement('b')
  name.textContent = p.name
  about.append(name)
  if (p.line) {
    const line = document.createElement('small')
    line.textContent = p.line
    line.title = p.line
    about.append(line)
  }
  b.append(face, about)
  b.addEventListener('click', () => call(p, room))
  return b
}

function picture(face, p) {
  const at = faces.get(p.id)
  if (at) {
    const i = document.createElement('img')
    i.alt = ''
    i.src = at
    i.addEventListener('error', () => {
      faces.set(p.id, false)
      face.replaceChildren(letter(p))
    })
    face.replaceChildren(i)
  } else {
    face.replaceChildren(letter(p))
  }
}

// (a server that is still the one before says no letter)
const letter = (p) => p.letter ?? [...p.name].find((c) => /[\p{L}\p{N}]/u.test(c)) ?? ''

/** Ask for the pictures of those who can be seen and have none yet, some at a time. */
let looking = false
let again = false
const seen = new Set()
const watcher = new IntersectionObserver((list) => {
  for (const e of list) {
    if (e.isIntersecting) seen.add(e.target.dataset.id)
    else seen.delete(e.target.dataset.id)
  }
  fetchFaces()
})

function look() {
  watcher.disconnect()
  seen.clear()
  for (const b of document.querySelectorAll('.person')) watcher.observe(b)
}

async function fetchFaces() {
  if (looking) {
    again = true
    return
  }
  looking = true
  const people = new Map(shown.people.map((p) => [p.id, p]))
  for (;;) {
    again = false
    const ids = [...seen].filter((id) => people.get(id)?.face && !faces.has(id)).slice(0, FACES)
    if (!ids.length) break
    const a = await asked('faces', { ids })
    const left = new Set(a?.left ?? [])
    const got = a?.faces ?? {}
    // one that never fits is not asked for again and again
    const stuck = !Object.keys(got).length
    for (const id of ids) if (got[id] || stuck || !left.has(id)) faces.set(id, /^data:image\/(png|jpeg|webp);base64,/.test(got[id] ?? '') ? got[id] : false)
    for (const b of document.querySelectorAll('.person')) {
      if (ids.includes(b.dataset.id)) picture(b.firstElementChild, people.get(b.dataset.id))
    }
  }
  looking = false
  if (again) fetchFaces()
}

/** One after the other: what is asked for last is what stays on the screen. */
let work = Promise.resolve()
let latest = 0

function in_turn(f) {
  latest += 1
  const mine = latest
  work = work.then(() => f(() => mine === latest)).catch(() => say(word('failed'), 'bad'))
  return work
}

function choose(id) {
  room = id
  frame()
  draw()
}

function open(id) {
  return in_turn(async (last) => {
    // another room was chosen meanwhile
    if (!last()) return
    say(word('opening'))
    const a = await asked('open', { room: id })
    if (!last()) return
    if (a?.state === 'opened') hint()
    else say(trouble(a), 'bad')
  })
}

let clicked = ''
let clickedAt = 0

function call(p, where) {
  const key = `${where} ${p.id}`
  if (clicked === key && Date.now() - clickedAt < 500) return
  clicked = key
  clickedAt = Date.now()
  in_turn(async (last) => {
    say(word('calling'))
    const a = await asked('call', { room: where, ids: [p.id] })
    if (['sent', 'sent_not_opened', 'just_called'].includes(a?.state)) {
      // a room that was chosen meanwhile stays
      if (where !== room && last()) choose(where)
      say(a.text, a.state === 'sent_not_opened' || a.server === false ? 'bad' : 'good')
    } else if (a?.state === 'elsewhere') {
      say(a.text, '', [
        [word('yes'), () => call(p, a.room.id)],
        [word('no'), hint]
      ])
      el('say').querySelector('button')?.focus()
    } else {
      say(trouble(a), 'bad')
    }
  })
}

el('refresh').addEventListener('click', load)
el('room').addEventListener('change', () => {
  choose(el('room').value)
  open(room)
})
el('open').addEventListener('click', () => open(room))
el('search').addEventListener('input', () => shown && draw())
el('everybody').addEventListener('change', () => shown && draw())
window.addEventListener('focus', () => {
  if (loadedAt && Date.now() - loadedAt > STALE) load()
})
load()
