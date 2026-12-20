// Floating pictures and text boxes, placed where Word puts them: an offset (or
// alignment) from the page, its margins, the column or the anchor paragraph.
// "Behind" and "In Front" objects are taken out of the text and positioned on
// their page; wrapped ones float beside the text, moved by margins to their
// offset. Positions go into a style sheet keyed by each object's data-fl
// (set by a decoration), so the editors' own DOM is never changed.
import type { Editor } from '@tiptap/core'
import { NodeSelection } from '@tiptap/pm/state'
import { PAGE_GAP, type PageInfo } from './extensions'

export interface FloatContext {
  paper: HTMLElement
  /** Screen pixels per CSS pixel of the page. */
  zoom: () => number
  info: () => PageInfo
  /** The page (from 0) at a height down the paper, in page px. */
  pageAt: (y: number) => number
}

type Attrs = { wrap: string; align: string | null; posX: number | null; posY: number | null; relX: string | null; relY: string | null; alignX: string | null; alignY: string | null }
type Box = { x: number; y: number; w: number; h: number }

const num = (v: string | undefined) => (v === undefined || v === '' || !Number.isFinite(Number(v)) ? null : Number(v))
function attrsOf(el: HTMLElement): Attrs | null {
  const d = el.dataset
  if (!d.wrap) return null
  return { wrap: d.wrap, align: d.align ?? null, posX: num(d.posX), posY: num(d.posY), relX: d.relX ?? null, relY: d.relY ?? null, alignX: d.alignX ?? null, alignY: d.alignY ?? null }
}

/** The floating objects in a root: the element that floats, the one holding its attributes, and the one drawn. */
function objects(root: HTMLElement) {
  const out: { outer: HTMLElement; box: HTMLElement; a: Attrs }[] = []
  for (const img of root.querySelectorAll<HTMLElement>('img[data-wrap]')) {
    const a = attrsOf(img)
    // In an editor the picture sits in a frame (for resizing); that frame floats.
    const outer = img.closest<HTMLElement>('[data-resize-container]') ?? img
    if (a) out.push({ outer, box: outer, a })
  }
  for (const tb of root.querySelectorAll<HTMLElement>('.text-box[data-wrap]')) {
    const a = attrsOf(tb)
    const outer = tb.parentElement
    if (a && outer?.classList.contains('text-box-anchor')) out.push({ outer, box: tb, a })
  }
  // A text box before what is inside it: moving the box moves its contents, so they are
  // measured once it is in place.
  const depth = (e: HTMLElement) => {
    let n = 0
    for (let p = e.parentElement?.closest('.text-box'); p && root.contains(p); p = p.parentElement?.closest('.text-box')) n++
    return n
  }
  return out.map((o) => ({ o, d: depth(o.outer) })).sort((x, y) => x.d - y.d).map((x) => x.o)
}

export function setupFloats(ctx: FloatContext) {
  const sheet = document.createElement('style')
  sheet.id = 'float-positions'
  document.head.appendChild(sheet)
  const roots = new Set<HTMLElement>()
  // An editor's root, kept: once destroyed, an editor no longer gives it.
  const rootOf = new WeakMap<Editor, HTMLElement>()
  let css = ''

  /** A rectangle in paper coordinates (page px, gaps between pages included). */
  const rect = (el: Element): Box => {
    const p = ctx.paper.getBoundingClientRect()
    const r = el.getBoundingClientRect()
    const z = ctx.zoom() || 1
    return { x: (r.left - p.left) / z, y: (r.top - p.top) / z, w: r.width / z, h: r.height / z }
  }
  const pageBox = (i: number) => {
    const info = ctx.info()
    const g = info.geoms[Math.min(i, info.geoms.length - 1)]
    return { ...g, top: g.top + i * PAGE_GAP }
  }

  /** Where an object goes, in paper coordinates, and the paragraph it is measured from. */
  function target(o: { outer: HTMLElement; box: HTMLElement; a: Attrs }, page?: number) {
    const { a } = o
    // The anchor paragraph: a picture's own; a text box follows the paragraph it was anchored in.
    let para: HTMLElement | null = o.outer.parentElement
    if (o.outer.classList.contains('text-box-anchor')) {
      let prev = o.outer.previousElementSibling as HTMLElement | null
      // Past page spacers and other floating boxes (they share the paragraph), but not an
      // in-line box: that one has a paragraph of its own, so this box goes by its own place.
      const floating = (e: HTMLElement) => e.classList.contains('text-box-anchor') && !!e.querySelector(':scope > .text-box[data-wrap]')
      // The first of a run of floating boxes: with no paragraph before them they all go by
      // its place, as they are saved in one paragraph.
      let first: HTMLElement = o.outer
      while (prev && (prev.classList.contains('page-spacer') || floating(prev))) {
        if (floating(prev)) first = prev
        prev = prev.previousElementSibling as HTMLElement | null
      }
      // Only a paragraph (a list's or quote's last one included) can hold it: after a table,
      // a section break or the like, the box goes by its own place, as it is saved.
      // Into a list, item or quote by its last block only: one ending in a table has none.
      const last = (b: HTMLElement | null): HTMLElement | null => {
        if (!b) return null
        if (/^(P|H[1-6])$/.test(b.tagName)) return b
        if (!/^(UL|OL|LI|BLOCKQUOTE)$/.test(b.tagName)) return null
        let c = b.lastElementChild as HTMLElement | null
        while (c && c.classList.contains('page-spacer')) c = c.previousElementSibling as HTMLElement | null
        return last(c)
      }
      para = last(prev) ?? first
    }
    if (!para) return null
    const pr = rect(para)
    const i = page ?? ctx.pageAt(pr.y)
    const g = pageBox(i)
    const size = rect(o.box)
    // The column: a table cell's or text box's text, a columns block's, or else the page's margins.
    const cell = para.closest<HTMLElement>('td, th, .text-box')
    const inCols = para.closest('.columns')
    let col = { x: g.marginLeft, w: g.width - g.marginLeft - g.marginRight }
    if (cell) {
      const c = rect(cell)
      const cs = getComputedStyle(cell)
      // A text box's border is inside its box; a cell's is shared with its neighbours.
      const bl = cell.classList.contains('text-box') ? parseFloat(cs.borderLeftWidth) || 0 : 0
      const br = cell.classList.contains('text-box') ? parseFloat(cs.borderRightWidth) || 0 : 0
      col = { x: c.x + bl + parseFloat(cs.paddingLeft), w: c.w - bl - br - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight) }
    } else if (inCols) col = { x: pr.x, w: pr.w }
    const along = (base: number, area: number, w: number, al: string | null) => (al === 'center' || al === 'middle' ? base + (area - w) / 2 : al === 'right' || al === 'bottom' ? base + area - w : base)
    // A margin's own area: the strip between the page edge and the text (inside and
    // outside taken as left and right, top and bottom, without mirrored margins).
    const hx =
      a.relX === 'page' ? { x: 0, w: g.width }
      : a.relX === 'margin' ? { x: g.marginLeft, w: g.width - g.marginLeft - g.marginRight }
      : a.relX === 'leftMargin' || a.relX === 'insideMargin' ? { x: 0, w: g.marginLeft }
      : a.relX === 'rightMargin' || a.relX === 'outsideMargin' ? { x: g.width - g.marginRight, w: g.marginRight }
      : col
    const x = a.posX != null ? hx.x + a.posX : along(hx.x, hx.w, size.w, a.alignX ?? a.align)
    const vy =
      a.relY === 'page' ? { y: g.top, h: g.height }
      : a.relY === 'margin' ? { y: g.top + g.marginTop, h: g.height - g.marginTop - g.marginBottom }
      : a.relY === 'topMargin' || a.relY === 'insideMargin' ? { y: g.top, h: g.marginTop }
      : a.relY === 'bottomMargin' || a.relY === 'outsideMargin' ? { y: g.top + g.height - g.marginBottom, h: g.marginBottom }
      : { y: pr.y, h: 0 }
    const y = a.posY != null ? vy.y + a.posY : along(vy.y, vy.h, size.h, a.alignY)
    return { x, y, para, pr, size, page: i, baseX: hx.x, baseY: vy.y }
  }

  /** Placement rules for the objects in an editor's DOM. */
  function rulesFor(root: HTMLElement) {
    let out = ''
    for (const o of objects(root)) {
      let key = o.outer.dataset.fl
      if (!key) continue
      const t = target(o)
      if (!t) continue
      // A copy in a repeated header row is placed on its own page, under a key of its
      // own: sharing the original's would move the original to the copy's place.
      if (o.outer.closest('.repeat-head')) {
        const src = (o.outer.dataset.flSrc ??= key)
        key = o.outer.dataset.fl = `${src}@${t.page}`
      }
      const sel = `.ProseMirror [data-fl="${key}"]`
      if (o.a.wrap === 'behind' || o.a.wrap === 'front') {
        // Measured from the block that holds it: its paragraph, or the text box's own anchor.
        const cb = rect(o.box === o.outer ? t.para : o.outer)
        const inner = o.box === o.outer ? sel : `${sel} > .text-box`
        out += `${inner}{left:${(t.x - cb.x).toFixed(2)}px;top:${(t.y - cb.y).toFixed(2)}px}\n`
      } else if (o.a.posX != null || o.a.posY != null || o.a.alignX || o.a.alignY || (o.a.relX && o.a.relX !== 'column') || (o.a.relY && o.a.relY !== 'paragraph')) {
        out += `${sel}{${floatMargins(o, t)}}\n`
      }
    }
    return out
  }

  /** Margins that move a wrapped object from where it floats to its offset. */
  function floatMargins(o: { outer: HTMLElement; a: Attrs }, t: NonNullable<ReturnType<typeof target>>) {
    const cs = getComputedStyle(t.para)
    const left = t.pr.x + parseFloat(cs.paddingLeft || '0')
    const right = t.pr.x + t.pr.w - parseFloat(cs.paddingRight || '0')
    // From where it would sit without the margin this sets: the line a picture
    // floats from, or the place a text box has in the text after its paragraph.
    const natural = rect(o.outer).y - parseFloat(getComputedStyle(o.outer).marginTop || '0')
    const top = Math.max(0, t.y - natural)
    const side = o.outer.classList.contains('align-right') ? 'right' : o.outer.classList.contains('align-center') || o.a.wrap === 'topBottom' ? 'center' : 'left'
    // Sideways it may reach past the paragraph, into a margin or to the page's edge.
    if (side === 'right') return `margin-right:${(right - (t.x + t.size.w)).toFixed(2)}px;margin-top:${top.toFixed(2)}px`
    const ml = (t.x - left).toFixed(2)
    return side === 'center' ? `margin-left:${ml}px;margin-right:auto;margin-top:${top.toFixed(2)}px` : `margin-left:${ml}px;margin-top:${top.toFixed(2)}px`
  }

  /** Places the objects of every editor; returns true if anything moved. */
  function place(): boolean {
    let next = ''
    for (const r of roots) {
      if (!r.isConnected) continue
      next += rulesFor(r)
      // The endnotes after the text, as drawn (not one open in an editor).
      for (const n of r.querySelectorAll<HTMLElement>(':scope > .endnotes > .note')) if (!n.querySelector('.ProseMirror')) placeStatic(n, ctx.pageAt(rect(n).y))
    }
    if (next === css) return false
    css = next
    sheet.textContent = css
    return true
  }

  /** Places the floating objects of a static header or footer, drawn on page `page`. */
  function placeStatic(root: HTMLElement, page: number) {
    for (const o of objects(root)) {
      const abs = o.a.wrap === 'behind' || o.a.wrap === 'front'
      o.outer.classList.add('wrap', `wrap-${o.a.wrap}`, `align-${o.a.align || 'left'}`)
      if (abs) {
        o.outer.classList.add('fl-abs')
        if (o.box === o.outer) o.outer.parentElement?.classList.add('fl-anchor')
      }
      const t = target(o, page)
      if (!t) continue
      if (abs) {
        const cb = rect(o.box === o.outer ? t.para : o.outer)
        o.box.style.left = `${t.x - cb.x}px`
        o.box.style.top = `${t.y - cb.y}px`
      } else {
        // Set, not added to, so placing the same drawing again changes nothing.
        for (const d of floatMargins(o, t).split(';')) {
          const [k, v] = d.split(':')
          if (k && v) o.outer.style.setProperty(k, v)
        }
      }
    }
  }

  // ------------------------------------------------------------ moving with the mouse

  /** Pictures and text boxes placed on the page can be dragged to a new place. */
  function draggable(editor: Editor) {
    const dom = editor.view.dom as HTMLElement
    roots.add(dom)
    rootOf.set(editor, dom)
    dom.addEventListener('mousedown', (e) => {
      if (e.button !== 0 || !editor.isEditable) return
      const t = e.target as HTMLElement
      // A picture anywhere; a text box by its frame, so its text can still be clicked into.
      const pic = t.closest<HTMLElement>('.fl-abs:not(.text-box-anchor)')
      const outer = pic ?? (t.matches('.text-box') && t.parentElement?.classList.contains('fl-abs') ? t.parentElement : null)
      if (!outer?.dataset.fl || outer.closest('.repeat-head')) return
      const pos = Number(outer.dataset.fl.split('-').pop())
      const node = editor.state.doc.nodeAt(pos)
      if (!node || !node.attrs.wrap) return
      e.preventDefault()
      editor.view.dispatch(editor.state.tr.setSelection(NodeSelection.create(editor.state.doc, pos)))
      editor.view.focus()
      const o = objects(outer.parentElement ?? dom).find((x) => x.outer === outer)
      const start = o && target(o)
      if (!o || !start) return
      const z = ctx.zoom() || 1
      const x0 = e.clientX
      const y0 = e.clientY
      const box = o.box
      let dx = 0
      let dy = 0
      const move = (ev: MouseEvent) => {
        dx = (ev.clientX - x0) / z
        dy = (ev.clientY - y0) / z
        box.classList.add('fl-dragging')
        // Drawn moved through a CSS variable on a style rule, not the node's own attributes.
        sheet.textContent = `${css}.ProseMirror [data-fl="${outer.dataset.fl}"]${box === outer ? '' : ' > .text-box'}{translate:${dx}px ${dy}px}`
      }
      const up = () => {
        window.removeEventListener('mousemove', move)
        window.removeEventListener('mouseup', up)
        box.classList.remove('fl-dragging')
        sheet.textContent = css
        if (Math.abs(dx) < 2 && Math.abs(dy) < 2) return
        // The new offset from the same page, margin, column or paragraph.
        const now = editor.state.doc.nodeAt(pos)
        if (!now) return
        const a = o.a
        const posX = Math.round((start.x + dx - start.baseX) * 100) / 100
        const posY = Math.round((start.y + dy - start.baseY) * 100) / 100
        editor.view.dispatch(
          editor.state.tr.setNodeMarkup(pos, undefined, { ...now.attrs, posX, posY, relX: a.relX ?? 'column', relY: a.relY ?? 'paragraph', alignX: null, alignY: null }),
        )
      }
      window.addEventListener('mousemove', move)
      window.addEventListener('mouseup', up)
    })
  }

  return {
    place,
    placeStatic,
    /** An editor whose floating objects are placed (and can be dragged). */
    track: draggable,
    untrack: (editor: Editor) => {
      const dom = rootOf.get(editor)
      if (dom) roots.delete(dom)
    },
  }
}
