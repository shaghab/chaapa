// Everything drawn around the text on each page: headers, footers, footnote
// areas and the comments pane, plus the small editors used to change them.
import { Editor, type AnyExtension } from '@tiptap/core'
import { PAGE_GAP, NOTE_SEPARATOR, sectionsOf, sectionHF, setSectionHF, formatPageNumber, toPx, type PageInfo, type NoteSize, type SectionHF } from './extensions'
import { collectNotes, commentRanges, fields, refreshFields, renderBlocks, roman, type Comment } from './features'
import type { PageSetup } from './api'

export type Slot = 'header' | 'footer'
export type SubKind = Slot | 'footnote' | 'endnote'

export interface ChromeContext {
  editor: Editor
  paper: HTMLElement
  page: () => PageSetup
  /** Screen pixels per CSS pixel of the page. */
  zoom: () => number
  extensions: () => AnyExtension[]
  /** A header, footer or note editor opened (or closed: null). */
  onSubEditor: (sub: Editor | null, kind: SubKind | null) => void
  /** Something was typed that will become part of the document. */
  markDirty: () => void
  author: () => { name: string; initials: string }
  /** Places the floating pictures and text boxes of a drawn header or footer. */
  placeStatic?: (root: HTMLElement, page: number) => void
  /** Pageless view: no headers or footers are drawn. */
  pageless?: () => boolean
}

const px = (inches: number) => inches * 96
const blank = (blocks: any[] | undefined) =>
  !blocks?.length || JSON.stringify(blocks).match(/"text":"[^"]*\S|"type":"(image|field|textBox|table)"/) === null

export function setupChrome(ctx: ChromeContext) {
  const { editor, paper } = ctx
  const layer = document.createElement('div')
  layer.id = 'page-layer'
  paper.appendChild(layer)
  // The sheets of paper, under the text.
  const sheets = document.createElement('div')
  sheets.id = 'sheet-layer'
  paper.prepend(sheets)
  const pane = document.createElement('div')
  pane.id = 'comments-pane'
  paper.appendChild(pane)
  const measurer = document.createElement('div')
  measurer.className = 'ProseMirror note-measure'
  document.body.appendChild(measurer)

  let info: PageInfo = { pages: 1, notes: [[]], geoms: [{ ...toPx(ctx.page()), top: 0 }], secs: [0] }
  let lastSig = ''
  let sub: { key: string; kind: SubKind; host: HTMLElement; editor: Editor; start: string; commit: (blocks: any[]) => void } | null = null

  const attrs = () => editor.state.doc.attrs as { evenOdd: boolean; comments: Record<string, Comment> | null }
  /** Every section's own headers, footers and numbering, for the current document. */
  let hfCache: { doc: unknown; list: SectionHF[] } | null = null
  const hfs = () => {
    const doc = editor.state.doc
    if (hfCache?.doc !== doc) {
      const n = sectionsOf(doc, ctx.page()).length
      hfCache = { doc, list: Array.from({ length: n }, (_, k) => sectionHF(doc, k)) }
    }
    return hfCache.list
  }
  const secOf = (page: number) => Math.min(info.secs[Math.min(page, info.secs.length - 1)] ?? 0, hfs().length - 1)
  /** Page i's number: on from the page before, or restarted where its section's first page asks. */
  const numbers = () => {
    const list = hfs()
    const out: number[] = []
    for (let i = 0; i < info.pages; i++) {
      const s = secOf(i)
      const first = i === 0 || secOf(i - 1) !== s
      const start = list[s]?.pageStart
      out.push(first && start != null ? start : i === 0 ? 1 : out[i - 1] + 1)
    }
    return out
  }
  /**
   * The header or footer a section shows for a kind: its own, or else the one it
   * is linked to in an earlier section. `src` is the section that holds it (the
   * first section when none does).
   */
  const resolveHF = (slot: Slot, sec: number, kind: string) => {
    const key = slot === 'header' ? 'headers' : 'footers'
    const list = hfs()
    for (let j = Math.min(sec, list.length - 1); j >= 0; j--) {
      const part = list[j][key]?.[kind]
      if (part) return { part, src: j }
    }
    return { part: undefined, src: 0 }
  }
  /** Page i's size and margins (px), and how far down the paper it starts, gaps left out. */
  const geometry = (i: number) => {
    const g = info.geoms[Math.min(i, info.geoms.length - 1)] ?? { ...toPx(ctx.page()), top: 0 }
    return { H: g.height, W: g.width, mt: g.marginTop, mb: g.marginBottom, ml: g.marginLeft, mr: g.marginRight, top: g.top }
  }
  /** The page (from 0) at a height down the paper, in page px. */
  const pageAt = (y: number) => {
    let i = 0
    while (i + 1 < info.pages && geometry(i + 1).top + (i + 1) * PAGE_GAP <= y) i++
    return i
  }
  /** Which header or footer a page uses: its section's first page, an even page, or the default. */
  const kindFor = (page: number, nums = numbers()) => {
    const s = secOf(page)
    if ((page === 0 || secOf(page - 1) !== s) && hfs()[s]?.titlePage) return 'first'
    if (attrs().evenOdd && (nums[page] ?? page + 1) % 2 === 0) return 'even'
    return 'default'
  }

  fields.resolve = (kind, el) => {
    if (kind === 'pages') return String(info.pages)
    const host = el.closest<HTMLElement>('[data-page]')
    let page: number
    if (host) page = Number(host.dataset.page)
    else {
      const r = el.getBoundingClientRect()
      page = pageAt((r.top - paper.getBoundingClientRect().top) / ctx.zoom())
    }
    page = Math.max(0, Math.min(page, info.pages - 1))
    return formatPageNumber(numbers()[page] ?? page + 1, hfs()[secOf(page)]?.pageFormat ?? null)
  }

  // ---------------------------------------------------------------- notes

  const heights = new Map<string, number>()
  function noteItem(kind: 'footnote' | 'endnote', n: number, content: any[], index: number) {
    const item = document.createElement('div')
    item.className = 'note'
    item.dataset.kind = kind
    item.dataset.index = String(index)
    const num = document.createElement('span')
    num.className = 'note-num'
    num.textContent = kind === 'endnote' ? roman(n) : String(n)
    const body = document.createElement('div')
    body.className = 'note-body'
    body.appendChild(renderBlocks(editor.schema, content))
    item.append(num, body)
    return item
  }

  /** Footnote references and the room each note's text needs. */
  function measureNotes(): NoteSize[] {
    // A note is as wide as the text of its section's pages.
    const secs = sectionsOf(editor.state.doc, ctx.page())
    return collectNotes(editor.state.doc, 'footnote').map(({ pos, node, n }) => {
      const p = (secs.find((s) => pos >= s.from && pos <= s.to) ?? secs[secs.length - 1]).page
      const width = px(p.width - p.marginLeft - p.marginRight)
      measurer.style.width = `${width}px`
      const key = `${width}|${n}|${JSON.stringify(node.attrs.content)}`
      let h = heights.get(key)
      if (h === undefined) {
        measurer.replaceChildren(noteItem('footnote', n, node.attrs.content, n - 1))
        h = measurer.firstElementChild!.getBoundingClientRect().height
        heights.set(key, h)
        if (heights.size > 2000) heights.clear()
      }
      return { pos, height: h }
    })
  }

  // ---------------------------------------------------------------- drawing

  function render(next?: PageInfo) {
    if (next) info = next
    const a = attrs()
    const footnotes = collectNotes(editor.state.doc, 'footnote')
    const list = hfs()
    const nums = numbers()
    const sig = JSON.stringify([info, list, a.evenOdd, footnotes.map((f) => f.node.attrs.content)])
    refreshFields(editor.view.dom)
    if (sig === lastSig) return
    lastSig = sig
    const byPos = new Map(footnotes.map((f) => [f.pos, f]))
    const out: HTMLElement[] = []
    const sheetEls: HTMLElement[] = []
    for (let i = 0; i < info.pages; i++) {
      const g = geometry(i)
      // Printed, there are no gaps between the pages.
      const pageTop = `${g.top}px + ${i} * var(--gap)`
      const pageBottom = `${g.top + g.H}px + ${i} * var(--gap)`
      const sheet = document.createElement('div')
      sheet.className = 'sheet'
      sheet.style.top = `calc(${pageTop})`
      sheet.style.width = `${g.W}px`
      sheet.style.height = `${g.H}px`
      sheetEls.push(sheet)
      for (const slot of (ctx.pageless?.() ? [] : ['header', 'footer']) as Slot[]) {
        const key = `${slot}:${i}`
        let el: HTMLElement
        if (sub?.key === key) el = sub.host
        else {
          el = document.createElement('div')
          el.appendChild(renderBlocks(editor.schema, resolveHF(slot, secOf(i), kindFor(i, nums)).part?.content))
        }
        const kind = kindFor(i, nums)
        const s = secOf(i)
        el.className = `hf ${slot} ProseMirror${sub?.key === key ? ' editing' : ''}`
        el.dataset.page = String(i)
        el.dataset.slot = slot
        el.dataset.label = `${kind === 'first' ? 'First Page ' : kind === 'even' ? 'Even Page ' : a.evenOdd ? 'Odd Page ' : ''}${slot === 'header' ? 'Header' : 'Footer'}${list.length > 1 ? ` -Section ${s + 1}-` : ''}`
        // Linked to an earlier section's: Word's "Same as Previous".
        if (s > 0 && resolveHF(slot, s, kind).src !== s) el.dataset.same = 'Same as Previous'
        else delete el.dataset.same
        el.style.left = `${g.ml}px`
        el.style.width = `${g.W - g.ml - g.mr}px`
        el.style.top = slot === 'header' ? `calc(${pageTop} + 0.5in)` : `calc(${pageBottom} - 0.5in)`
        refreshFields(el)
        out.push(el)
      }
      const notes = (info.notes[i] ?? []).map((p) => byPos.get(p)).filter((f) => !!f)
      if (notes.length) {
        const box = document.createElement('div')
        box.className = 'page-notes ProseMirror'
        box.dataset.page = String(i)
        box.style.left = `${g.ml}px`
        box.style.width = `${g.W - g.ml - g.mr}px`
        box.style.top = `calc(${pageBottom} - ${g.mb}px)`
        box.style.setProperty('--sep', `${NOTE_SEPARATOR}px`)
        for (const f of notes) {
          const key = `footnote:${f.n - 1}`
          if (sub?.key === key) box.appendChild(sub.host.closest('.note') ?? sub.host)
          else box.appendChild(noteItem('footnote', f.n, f.node.attrs.content, f.n - 1))
        }
        out.push(box)
      }
    }
    layer.replaceChildren(...out)
    sheets.replaceChildren(...sheetEls)
    for (const el of out) {
      if (el.classList.contains('hf') && !el.classList.contains('editing')) ctx.placeStatic?.(el, Number(el.dataset.page))
      // A note's text as drawn, not the one open in an editor (that one is placed as it is edited).
      else if (el.classList.contains('page-notes')) for (const n of el.querySelectorAll<HTMLElement>(':scope > .note')) if (!n.querySelector('.ProseMirror')) ctx.placeStatic?.(n, Number(el.dataset.page))
    }
    renderComments()
  }

  // ---------------------------------------------------------------- small editors

  function open(kind: SubKind, key: string, host: HTMLElement, blocks: any[] | undefined, commit: (blocks: any[]) => void) {
    close()
    host.replaceChildren()
    const e = new Editor({
      element: host,
      extensions: ctx.extensions(),
      content: { type: 'doc', content: blocks?.length ? blocks : [{ type: 'paragraph' }] },
      editorProps: { attributes: { 'aria-label': kind } },
    })
    sub = { key, kind, host, editor: e, start: JSON.stringify(e.getJSON().content), commit }
    host.classList.add('editing')
    // The editor makes its own .ProseMirror inside the host; the host only frames it.
    host.classList.remove('ProseMirror')
    paper.classList.toggle('hf-editing', kind === 'header' || kind === 'footer')
    // Focus now, not on the next frame, so the first key typed lands here.
    e.commands.setTextSelection(e.state.doc.content.size - 1)
    e.view.focus()
    e.on('update', () => refreshFields(host))
    refreshFields(host)
    ctx.onSubEditor(e, kind)
  }

  /** Copies what has been typed in the open header/footer/note editor into the document, keeping it open. */
  function flush() {
    saveComment?.()
    if (!sub) return
    const blocks = sub.editor.getJSON().content ?? []
    const json = JSON.stringify(blocks)
    if (json === sub.start) return
    sub.start = json
    sub.commit(blocks)
  }

  /** Closes the open header/footer/note editor, saving what was typed. */
  function close() {
    if (!sub) return
    const s = sub
    sub = null
    const blocks = s.editor.getJSON().content ?? []
    s.editor.destroy()
    paper.classList.remove('hf-editing')
    lastSig = ''
    // Opening and closing without a change leaves the document as it was.
    if (JSON.stringify(blocks) !== s.start) s.commit(blocks)
    ctx.onSubEditor(null, null)
    render()
  }

  function editHeaderFooter(slot: Slot, page: number) {
    page = Math.max(0, Math.min(page, info.pages - 1))
    // Closing re-draws the page layer, so it must happen before the host is looked up.
    close()
    render()
    const host = layer.querySelector<HTMLElement>(`.hf.${slot}[data-page="${page}"]`)
    if (!host) return
    const kind = kindFor(page)
    const key = slot === 'header' ? 'headers' : 'footers'
    // A linked header is the earlier section's: typing in it changes that one, as in Word.
    const { part, src } = resolveHF(slot, secOf(page), kind)
    open(slot, `${slot}:${page}`, host, part?.content, (blocks) => {
      const own = hfs()[src]?.[key] ?? null
      const map = { ...(own ?? {}) }
      // Emptied: the first section has no header then; a later one keeps an empty
      // one of its own, so it doesn't go back to showing the previous section's.
      if (blank(blocks) && src === 0) delete map[kind]
      else map[kind] = { type: 'doc', content: blank(blocks) ? [{ type: 'paragraph' }] : blocks }
      const value = Object.keys(map).length ? map : null
      if (JSON.stringify(value) !== JSON.stringify(own)) editor.view.dispatch(setSectionHF(editor.state.tr, src, { [key]: value }))
    })
    host.scrollIntoView({ block: 'nearest' })
  }

  function editNote(kind: 'footnote' | 'endnote', index: number) {
    // Closing re-draws the page layer and may commit a note, so it comes first.
    close()
    const list = collectNotes(editor.state.doc, kind)
    const note = list[index]
    if (!note) return
    render()
    const root = kind === 'footnote' ? layer : editor.view.dom
    const item = root.querySelector<HTMLElement>(`.note[data-kind="${kind}"][data-index="${index}"]`)
    const host = item?.querySelector<HTMLElement>('.note-body')
    if (!host) return
    open(kind, `${kind}:${index}`, host, note.node.attrs.content, (blocks) => {
      const now = collectNotes(editor.state.doc, kind)[index]
      if (!now || JSON.stringify(now.node.attrs.content) === JSON.stringify(blocks)) return
      editor.view.dispatch(editor.state.tr.setNodeMarkup(now.pos, undefined, { ...now.node.attrs, content: blocks }))
    })
    host.scrollIntoView({ block: 'nearest' })
  }

  /** Inserts a footnote or endnote at the caret and opens its text. */
  function insertNote(kind: 'footnote' | 'endnote') {
    close()
    const at = editor.state.selection.to
    editor.chain().focus().setTextSelection(at).insertContent({ type: 'footnote', attrs: { kind, content: [{ type: 'paragraph' }] } }).run()
    const index = collectNotes(editor.state.doc, kind).findIndex((n) => n.pos === at)
    // Wait for the page layout to make room for the note.
    const go = () => editNote(kind, Math.max(0, index))
    window.addEventListener('chaapa:layouted', go, { once: true })
    setTimeout(() => {
      window.removeEventListener('chaapa:layouted', go)
      if (!sub) go()
    }, 300)
  }

  layer.addEventListener('dblclick', (e) => {
    const t = e.target as HTMLElement
    const hf = t.closest<HTMLElement>('.hf')
    if (hf && !hf.classList.contains('editing')) return editHeaderFooter(hf.dataset.slot as Slot, Number(hf.dataset.page))
    const note = t.closest<HTMLElement>('.note')
    if (note && !note.classList.contains('editing')) editNote('footnote', Number(note.dataset.index))
  })
  editor.view.dom.addEventListener('dblclick', (e) => {
    const note = (e.target as HTMLElement).closest<HTMLElement>('.endnotes .note')
    if (note) editNote('endnote', Number(note.dataset.index))
  })
  // Clicking anywhere else in the document closes the small editor.
  document.addEventListener('mousedown', (e) => {
    if (!sub) return
    const t = e.target as HTMLElement
    if (sub.host.contains(t) || t.closest('.ribbon, .tabs, .menu, .titlebar, #findbar, .dialog, .statusbar')) return
    close()
  })

  // ---------------------------------------------------------------- comments

  const cards = new Map<string, HTMLElement>()
  let commentTimer = 0
  /** The comment card's text not yet copied into the document, if any. */
  let saveComment: (() => void) | null = null

  function setComment(id: string, c: Comment | null) {
    const all = { ...(attrs().comments ?? {}) }
    if (c) all[id] = c
    else delete all[id]
    return editor.state.tr.setDocAttribute('comments', Object.keys(all).length ? all : null)
  }

  function renderComments() {
    const comments = attrs().comments ?? {}
    const ranges = commentRanges(editor.state.doc)
    const ids = Object.keys(comments).filter((id) => ranges.has(id)).sort((a, b) => ranges.get(a)!.from - ranges.get(b)!.from)
    paper.closest('#zoom-box')?.classList.toggle('has-comments', ids.length > 0)
    for (const [id, card] of cards) if (!ids.includes(id)) (card.remove(), cards.delete(id))
    const z = ctx.zoom()
    const top0 = paper.getBoundingClientRect().top
    const { from, to } = editor.state.selection
    let floor = 0
    for (const id of ids) {
      const c = comments[id]
      const r = ranges.get(id)!
      let card = cards.get(id)
      if (!card) {
        card = makeCard(id)
        cards.set(id, card)
        pane.appendChild(card)
      }
      const ta = card.querySelector('textarea')!
      if (document.activeElement !== ta && ta.value !== c.text) ta.value = c.text
      fit(ta)
      card.querySelector('.c-author')!.textContent = c.author || 'Author'
      card.querySelector('.c-date')!.textContent = c.date ? new Date(c.date).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }) : ''
      card.querySelector('.c-avatar')!.textContent = (c.initials || initials(c.author || 'A')).slice(0, 2).toUpperCase()
      let y = 0
      try {
        y = (editor.view.coordsAtPos(r.from).top - top0) / z
      } catch {
        /* not drawn yet */
      }
      const top = Math.max(y - 6, floor)
      card.style.top = `${top}px`
      floor = top + card.offsetHeight + 8
      card.classList.toggle('active', from <= r.to && to >= r.from)
    }
  }

  function makeCard(id: string) {
    const card = document.createElement('div')
    card.className = 'comment-card'
    card.dataset.id = id
    card.innerHTML = `<div class="c-head"><span class="c-avatar"></span><div><div class="c-author"></div><div class="c-date"></div></div><button class="c-delete" title="Delete comment">×</button></div><textarea rows="1" placeholder="Add a comment..."></textarea>`
    const ta = card.querySelector('textarea')!
    const save = () => {
      clearTimeout(commentTimer)
      if (saveComment === save) saveComment = null
      const c = attrs().comments?.[id]
      if (c && c.text !== ta.value) editor.view.dispatch(setComment(id, { ...c, text: ta.value }))
    }
    ta.addEventListener('input', () => {
      fit(ta)
      // Another card's pending text goes in first; one timer serves all cards.
      if (saveComment && saveComment !== save) saveComment()
      clearTimeout(commentTimer)
      saveComment = save
      commentTimer = window.setTimeout(save, 400)
      ctx.markDirty()
    })
    ta.addEventListener('blur', save)
    ta.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') (ta.blur(), editor.commands.focus())
    })
    card.addEventListener('mousedown', (e) => {
      if ((e.target as HTMLElement).closest('.c-delete')) {
        e.preventDefault()
        deleteComment(id)
        return
      }
      const r = commentRanges(editor.state.doc).get(id)
      if (r && e.target !== ta) {
        e.preventDefault()
        editor.chain().focus().setTextSelection(r).run()
      }
    })
    return card
  }

  function fit(ta: HTMLTextAreaElement) {
    ta.style.height = 'auto'
    ta.style.height = `${ta.scrollHeight}px`
  }

  function newComment() {
    close()
    let { from, to, empty } = editor.state.selection
    if (empty) {
      // Comment on the word at the caret.
      const $p = editor.state.doc.resolve(from)
      // One character per position, so offsets line up (notes and pictures count as one).
      const text = $p.parent.textBetween(0, $p.parent.content.size, undefined, '\ufffc')
      let s = $p.parentOffset
      let e = s
      while (s > 0 && /\w/.test(text[s - 1])) s--
      while (e < text.length && /\w/.test(text[e])) e++
      if (e === s) return false
      from = $p.start() + s
      to = $p.start() + e
    }
    const id = `c${Date.now().toString(36)}`
    const me = ctx.author()
    const tr = setComment(id, { author: me.name, initials: me.initials, date: new Date().toISOString().replace(/\.\d+Z$/, 'Z'), text: '' })
    tr.addMark(from, to, editor.schema.marks.comment.create({ id }))
    editor.view.dispatch(tr)
    render()
    requestAnimationFrame(() => cards.get(id)?.querySelector('textarea')?.focus())
    return true
  }

  function deleteComment(id?: string) {
    id ??= activeComment() ?? undefined
    if (!id) return false
    const tr = setComment(id, null)
    tr.removeMark(0, tr.doc.content.size, editor.schema.marks.comment.create({ id }))
    editor.view.dispatch(tr)
    return true
  }

  function activeComment(): string | null {
    const focused = (document.activeElement as HTMLElement | null)?.closest<HTMLElement>('.comment-card')
    if (focused) return focused.dataset.id!
    const { from, to } = editor.state.selection
    for (const [id, r] of commentRanges(editor.state.doc)) if (from <= r.to && to >= r.from && attrs().comments?.[id]) return id
    return null
  }

  function gotoComment(dir: 1 | -1) {
    const ranges = [...commentRanges(editor.state.doc).values()].sort((a, b) => a.from - b.from)
    if (!ranges.length) return
    const at = editor.state.selection.from
    const next = dir > 0 ? ranges.find((r) => r.from > at) ?? ranges[0] : [...ranges].reverse().find((r) => r.from < at) ?? ranges[ranges.length - 1]
    editor.chain().focus().setTextSelection(next).scrollIntoView().run()
  }

  let paneFrame = 0
  editor.on('transaction', () => {
    if (!paneFrame) paneFrame = requestAnimationFrame(() => ((paneFrame = 0), renderComments()))
  })

  /** The open header or footer: its page, section and kind, and whether it is linked to the previous section's. */
  function openHF() {
    if (!sub || (sub.kind !== 'header' && sub.kind !== 'footer')) return null
    const page = Number(sub.host.dataset.page ?? 0)
    const slot = sub.kind as Slot
    const sec = secOf(page)
    const kind = kindFor(page)
    return { slot, page, sec, kind, linked: sec > 0 && resolveHF(slot, sec, kind).src !== sec }
  }

  /** Word's "Link to Previous" for the open header or footer. */
  function setLinked(link: boolean) {
    const o = openHF()
    if (!o || o.sec === 0 || o.linked === link) return
    close()
    const key = o.slot === 'header' ? 'headers' : 'footers'
    const map = { ...(hfs()[o.sec][key] ?? {}) }
    if (link) delete map[o.kind]
    // Unlinked, the section starts with a copy of what it showed.
    else map[o.kind] = resolveHF(o.slot, o.sec, o.kind).part ?? { type: 'doc', content: [{ type: 'paragraph' }] }
    editor.view.dispatch(setSectionHF(editor.state.tr, o.sec, { [key]: Object.keys(map).length ? map : null }))
    render()
    editHeaderFooter(o.slot, o.page)
  }

  return {
    render,
    measureNotes,
    openHF,
    setLinked,
    /** The section page i starts in. */
    sectionOfPage: secOf,
    flush,
    close,
    editHeaderFooter,
    editNote,
    insertNote,
    newComment,
    deleteComment,
    gotoComment,
    current: () => sub,
    pageAt,
    /** The last layout: pages, their notes and geometry. */
    info: () => info,
    pageOfSelection: () => {
      try {
        return Number(fields.resolve('page', (editor.view.domAtPos(editor.state.selection.from).node as HTMLElement).parentElement ?? editor.view.dom)) - 1
      } catch {
        return 0
      }
    },
  }
}

export const initials = (name: string) =>
  name
    .split(/[\s._-]+/)
    .filter(Boolean)
    .map((w) => w[0])
    .join('')
    .slice(0, 2)
    .toUpperCase() || 'A'
