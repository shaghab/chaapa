import { Extension, Node, mergeAttributes } from '@tiptap/core'
import { Plugin, PluginKey, EditorState } from '@tiptap/pm/state'
import { Decoration, DecorationSet, EditorView } from '@tiptap/pm/view'
import type { Node as PMNode } from '@tiptap/pm/model'
import { TableCell, TableRow } from '@tiptap/extension-table'

declare module '@tiptap/core' {
  interface Commands<ReturnType> {
    paragraphFormat: {
      setLineSpacing: (value: string | null) => ReturnType
      setParagraphSpacing: (before: number | null, after: number | null) => ReturnType
      indent: () => ReturnType
      outdent: () => ReturnType
    }
    pageBreak: {
      setPageBreak: () => ReturnType
    }
  }
}

const BLOCKS = ['paragraph', 'heading']
/**
 * Line spacing: an exact height ("12pt") or a multiple of the font's single
 * line (--lm), which CSS multiplies by the font's own line factor (--lf).
 */
export const lineStyle = (v: string) => (v.endsWith('pt') ? `line-height:${v}` : `--lm:${parseFloat(v) || 1}`)
const numAttr = (v: string | null) => (v == null || v === '' ? null : Number(v))

/** Line spacing, space before/after and left indent for paragraphs and headings. */
export const ParagraphFormat = Extension.create({
  name: 'paragraphFormat',

  addGlobalAttributes() {
    return [
      {
        types: BLOCKS,
        attributes: {
          lineHeight: {
            default: null,
            parseHTML: (el) => el.getAttribute('data-line-height'),
            renderHTML: (a) => (a.lineHeight ? { 'data-line-height': a.lineHeight, style: lineStyle(String(a.lineHeight)) } : {}),
          },
          spaceBefore: {
            default: null,
            parseHTML: (el) => numAttr(el.getAttribute('data-space-before')),
            renderHTML: (a) => (a.spaceBefore != null ? { 'data-space-before': a.spaceBefore, style: `padding-top:${a.spaceBefore}pt` } : {}),
          },
          spaceAfter: {
            default: null,
            parseHTML: (el) => numAttr(el.getAttribute('data-space-after')),
            renderHTML: (a) => (a.spaceAfter != null ? { 'data-space-after': a.spaceAfter, style: `padding-bottom:${a.spaceAfter}pt` } : {}),
          },
          indent: {
            default: 0,
            parseHTML: (el) => Number(el.getAttribute('data-indent') || 0),
            renderHTML: (a) => (a.indent ? { 'data-indent': a.indent, style: `margin-left:${a.indent * 0.5}in` } : {}),
          },
        },
      },
    ]
  },

  addCommands() {
    const update =
      (fn: (attrs: Record<string, any>) => Record<string, any> | null) =>
      ({ state, tr, dispatch }: { state: EditorState; tr: any; dispatch: any }) => {
        const { from, to } = state.selection
        let changed = false
        state.doc.nodesBetween(from, to, (node, pos) => {
          if (!BLOCKS.includes(node.type.name)) return true
          const next = fn(node.attrs)
          if (next) {
            tr.setNodeMarkup(pos, undefined, { ...node.attrs, ...next })
            changed = true
          }
          return false
        })
        if (changed && dispatch) dispatch(tr)
        return changed
      }
    return {
      setLineSpacing: (value) => update(() => ({ lineHeight: value })),
      setParagraphSpacing: (before, after) => update(() => ({ spaceBefore: before, spaceAfter: after })),
      indent:
        () =>
        ({ editor, chain }) => {
          if (editor.isActive('listItem')) return chain().sinkListItem('listItem').run()
          return chain().command(update((a) => ({ indent: Math.min(8, (a.indent || 0) + 1) }))).run()
        },
      outdent:
        () =>
        ({ editor, chain }) => {
          if (editor.isActive('listItem')) return chain().liftListItem('listItem').run()
          return chain().command(update((a) => (a.indent ? { indent: a.indent - 1 } : null))).run()
        },
    }
  },

  addKeyboardShortcuts() {
    return {
      Tab: ({ editor }) => {
        if (editor.isActive('table')) return false // move between cells
        if (editor.isActive('listItem')) return editor.commands.sinkListItem('listItem') || true
        return editor.commands.command(({ tr }) => {
          tr.insertText('\t')
          return true
        })
      },
      'Shift-Tab': ({ editor }) => {
        if (editor.isActive('table')) return false
        return editor.commands.outdent() || true
      },
    }
  },
})

/** A hard page break (Ctrl+Enter). */
export const PageBreak = Node.create({
  name: 'pageBreak',
  // Outrank HardBreak, which also binds Mod-Enter.
  priority: 1000,
  group: 'block',
  atom: true,
  selectable: true,
  parseHTML: () => [{ tag: 'div[data-page-break]' }],
  renderHTML: ({ HTMLAttributes }) => ['div', mergeAttributes(HTMLAttributes, { 'data-page-break': '', class: 'page-break' }), ['span', {}, 'Page Break']],
  addCommands() {
    return {
      setPageBreak:
        () =>
        ({ chain }) =>
          chain().insertContent([{ type: 'pageBreak' }, { type: 'paragraph' }]).run(),
    }
  },
  addKeyboardShortcuts() {
    return { 'Mod-Enter': () => this.editor.commands.setPageBreak() }
  },
})

/** Table row that can be kept on one page (Word: "Allow row to break across pages" off). */
export const WordTableRow = TableRow.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      cantSplit: {
        default: false,
        parseHTML: (el) => el.hasAttribute('data-keep-together'),
        renderHTML: (a) => (a.cantSplit ? { 'data-keep-together': '' } : {}),
      },
    }
  },
})

/** Table cell with shading (background colour). */
export const ShadedTableCell = TableCell.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      backgroundColor: {
        default: null,
        parseHTML: (el) => el.style.backgroundColor || null,
        renderHTML: (a) => (a.backgroundColor ? { style: `background-color:${a.backgroundColor}` } : {}),
      },
    }
  },
})

// ------------------------------------------------------------------ pages

export interface PageGeometry {
  /** All in CSS px (96 per inch). */
  height: number
  marginTop: number
  marginBottom: number
}

/** A footnote reference and the height its text needs at the page bottom. */
export interface NoteSize {
  pos: number
  height: number
}

export const PAGE_GAP = 28
/** Printed, a cut cell's filler stops this much short of the sheet end, so it can't spill onto the next sheet. */
const CELL_PRINT_SLACK = 6
/** Room for the short rule above a page's footnotes. */
export const NOTE_SEPARATOR = 14
const pageKey = new PluginKey<{ decos: DecorationSet; sig: string }>('pagination')

export interface PageInfo {
  pages: number
  /** Footnote reference positions on each page. */
  notes: number[][]
}

/**
 * Lays the document out as separate pages, like Word's Print Layout.
 * Measures each block and inserts a spacer where a page ends: before a block,
 * between two lines of a paragraph, or between two table rows. A table row
 * that reaches past the page end is split inside its cells, as Word allows by
 * default, each cell going on at the top of the next page; a row kept together
 * moves to the next page whole unless it is taller than a page. Paragraphs keep
 * at least two lines on each page (widow and orphan control), and each page
 * keeps room at its bottom for the footnotes referenced on it.
 */
export function createPagination(
  getGeometry: () => PageGeometry,
  getZoom: () => number,
  getNotes: () => NoteSize[],
  onLayout: (info: PageInfo) => void,
) {
  return Extension.create({
    name: 'pagination',
    addProseMirrorPlugins() {
      return [
        new Plugin({
          key: pageKey,
          state: {
            init: () => ({ decos: DecorationSet.empty, sig: '' }),
            apply(tr, value) {
              const meta = tr.getMeta(pageKey)
              if (meta) return meta
              const decos = value.decos.map(tr.mapping, tr.doc)
              // Spacers dropped by the edit (a replaced document) must be laid out again,
              // even where the new layout comes out the same as the last one.
              const kept = decos.find().length === value.decos.find().length
              return { decos, sig: kept ? value.sig : '' }
            },
          },
          props: {
            decorations: (state) => pageKey.getState(state)?.decos,
          },
          view(view) {
            let raf = 0
            // A layout that keeps changing its own result stops after a few rounds.
            let rounds = 0
            const schedule = (fromLayout = false) => {
              if (!fromLayout) rounds = 0
              else if (++rounds > 6) return
              cancelAnimationFrame(raf)
              raf = requestAnimationFrame(() => {
                const changed = layout(view, getGeometry(), getZoom(), getNotes(), onLayout)
                if (changed) schedule(true)
              })
            }
            const onLoad = (e: Event) => {
              if ((e.target as HTMLElement).tagName === 'IMG') schedule()
            }
            const relayout = () => schedule()
            view.dom.addEventListener('load', onLoad, true)
            window.addEventListener('chaapa:relayout', relayout)
            schedule()
            return {
              update: (v, prev) => {
                if (v.state.doc !== prev.doc) schedule()
              },
              destroy() {
                cancelAnimationFrame(raf)
                view.dom.removeEventListener('load', onLoad, true)
                window.removeEventListener('chaapa:relayout', relayout)
              },
            }
          },
        }),
      ]
    },
  })
}

/** cell: a cut inside a table cell, whose borders must stop at the page margins. */
type Spacer = { pos: number; h: number; kind: 'block' | 'line' | 'row'; indent: number; cols: number; cell?: boolean }

function layout(view: EditorView, g: PageGeometry, zoom: number, notes: NoteSize[], onLayout: (info: PageInfo) => void): boolean {
  if (!view.dom.isConnected) return false
  const contentH = g.height - g.marginTop - g.marginBottom
  const box = view.dom.getBoundingClientRect()
  const origin = box.top
  // Current spacers. Those inside the cells of a split row sit side by side, not
  // one under another, so they are kept per cell and the row's growth is measured.
  const spacers: { top: number; h: number }[] = []
  const cellSpacers = new Map<HTMLElement, { top: number; h: number }[]>()
  for (const el of view.dom.querySelectorAll<HTMLElement>('.page-spacer')) {
    const r = el.getBoundingClientRect()
    const s = { top: (r.top - origin) / zoom, h: r.height / zoom }
    const cell = el.parentElement?.closest<HTMLElement>('td, th')
    if (cell && view.dom.contains(cell)) cellSpacers.set(cell, [...(cellSpacers.get(cell) ?? []), s])
    else spacers.push(s)
  }
  const splitRows = new Map<HTMLElement, { bottom: number; shift: number }>()
  for (const cell of cellSpacers.keys()) {
    const tr = cell.parentElement as HTMLElement
    if (splitRows.has(tr)) continue
    // Grown by: tallest cell with its spacers, less tallest cell without them.
    let withS = 0
    let withoutS = 0
    for (const c of Array.from((tr as HTMLTableRowElement).cells)) {
      const kids = Array.from(c.children) as HTMLElement[]
      if (!kids.length) continue
      const h = (kids[kids.length - 1].getBoundingClientRect().bottom - kids[0].getBoundingClientRect().top) / zoom
      const own = (cellSpacers.get(c) ?? []).reduce((a, x) => a + x.h, 0)
      withS = Math.max(withS, h)
      withoutS = Math.max(withoutS, h - own)
    }
    splitRows.set(tr, { bottom: (tr.getBoundingClientRect().bottom - origin) / zoom, shift: Math.max(0, withS - withoutS) })
  }
  /** Position with the current spacers taken out; inside a split row, give the cell. */
  const natural = (clientY: number, cell?: HTMLElement) => {
    const y = (clientY - origin) / zoom
    let shift = 0
    for (const s of spacers) if (s.top < y - 0.5) shift += s.h
    for (const r of splitRows.values()) if (r.bottom < y + 0.5) shift += r.shift
    for (const s of (cell && cellSpacers.get(cell)) ?? []) if (s.top < y - 0.5) shift += s.h
    return y - shift
  }
  const indentOf = (el: HTMLElement) => Math.max(0, (el.getBoundingClientRect().left - box.left) / zoom)

  // Footnote references, with where they sit on the page.
  const refs = notes
    .map((n) => {
      try {
        return { ...n, y: natural(view.coordsAtPos(n.pos).top) }
      } catch {
        return null
      }
    })
    .filter((n): n is NoteSize & { y: number } => !!n)
  const notesIn = (from: number, to: number) => refs.filter((n) => n.pos >= from && n.pos < to)

  // Layout units: top-level blocks, list paragraphs, tables, and the endnotes block.
  type Unit = { pos: number; end: number; el: HTMLElement; kind: 'block' | 'text' | 'table' | 'break' }
  const units: Unit[] = []
  const add = (node: PMNode, pos: number) => {
    const name = node.type.name
    if (name === 'bulletList' || name === 'orderedList' || name === 'listItem') {
      node.forEach((child, off) => add(child, pos + 1 + off))
      return
    }
    const el = view.nodeDOM(pos) as HTMLElement | null
    if (!(el instanceof HTMLElement)) return
    const kind = name === 'pageBreak' ? 'break' : name === 'table' ? 'table' : node.isTextblock ? 'text' : 'block'
    units.push({ pos, end: pos + node.nodeSize, el, kind })
  }
  view.state.doc.forEach((node, offset) => add(node, offset))
  const endnotes = view.dom.querySelector<HTMLElement>(':scope > .endnotes')
  if (endnotes) units.push({ pos: view.state.doc.content.size, end: view.state.doc.content.size, el: endnotes, kind: 'block' })

  const fill = (used: number) => Math.max(0, Math.round(contentH - used)) + g.marginBottom + PAGE_GAP + g.marginTop
  const wanted: Spacer[] = []
  const pageNotes: number[][] = [[]]
  let pageStart = 0
  let noteH = 0
  const noteCost = (list: { height: number }[]) => list.reduce((a, n) => a + n.height, 0) + (noteH === 0 && list.length ? NOTE_SEPARATOR : 0)
  const fits = (bottom: number, list: { height: number }[]) => bottom - pageStart + noteH + noteCost(list) <= contentH + 0.5
  const take = (list: (NoteSize & { y: number })[]) => {
    noteH += noteCost(list)
    pageNotes[pageNotes.length - 1].push(...list.map((n) => n.pos))
  }
  const newPage = (s: Omit<Spacer, 'h'>, at: number) => {
    wanted.push({ ...s, h: fill(at - pageStart) })
    pageStart = at
    noteH = 0
    pageNotes.push([])
  }

  for (const u of units) {
    const r = u.el.getBoundingClientRect()
    const top = natural(r.top)
    // Through natural() too: a block split earlier holds spacers of its own.
    const bottom = natural(r.bottom)
    if (u.kind === 'break') {
      newPage({ pos: u.end, kind: 'block', indent: 0, cols: 0 }, bottom)
      continue
    }
    const own = notesIn(u.pos, u.end)
    if (fits(bottom, own)) {
      take(own)
      continue
    }
    const empty = top <= pageStart + 0.5
    if (u.kind === 'text') {
      const lines = lineStarts(view, u.pos, u.end, natural)
      if (lines.length > 1) {
        splitLines(lines, top, bottom)
        continue
      }
    }
    if (u.kind === 'table') {
      const rows: { pos: number; node: PMNode; el: HTMLElement; top: number; bottom: number }[] = []
      const table = view.state.doc.nodeAt(u.pos)
      table?.forEach((node, off) => {
        const pos = u.pos + 1 + off
        const el = view.nodeDOM(pos) as HTMLElement | null
        if (!(el instanceof HTMLElement)) return
        const rr = el.getBoundingClientRect()
        rows.push({ pos, node, el, top: natural(rr.top), bottom: natural(rr.bottom) })
      })
      const tall = (r: { top: number; bottom: number }) => r.bottom - r.top > contentH + 0.5
      if (rows.length) {
        const cols = (u.el.querySelector('tr') as HTMLTableRowElement | null)?.cells.length ?? 1
        const before = (i: number, at: number) =>
          i === 0 ? newPage({ pos: u.pos, kind: 'block', indent: indentOf(u.el), cols: 0 }, top) : newPage({ pos: rows[i].pos, kind: 'row', indent: indentOf(u.el), cols }, at)
        rows.forEach((row, i) => {
          const end = i + 1 < rows.length ? rows[i + 1].pos : u.end
          const list = notesIn(row.pos, end)
          const isLast = i === rows.length - 1
          const rowBottom = isLast ? bottom : row.bottom
          const place = () => (take(list), overflow(rowBottom))
          if (fits(rowBottom, list) || (row.top <= pageStart + 0.5 && !tall(row))) return place()
          // Kept together: the whole row moves on, unless it can't fit on any page.
          if (row.node.attrs.cantSplit && !tall(row)) return (before(i, row.top), place())
          // Otherwise it breaks across the pages, as Word allows by default.
          if (splitRow(row)) return overflow(rowBottom)
          // Nothing of it fits on this page: start it on the next one.
          before(i, row.top)
          if (fits(rowBottom, list)) return place()
          splitRow(row)
          overflow(rowBottom)
        })
        continue
      }
    }
    if (!empty) newPage({ pos: u.pos, kind: 'block', indent: indentOf(u.el), cols: 0 }, top)
    take(own)
    overflow(bottom)

    /**
     * A row that runs past the page end: each cell is cut where the page ends
     * (between lines, or before a block) and goes on at the top of the next
     * page. Footnotes go to the page their reference lands on, and the room
     * they take is kept free above them. Returns false, changing nothing, when
     * none of the row's text fits on the current page.
     */
    function splitRow(row: { pos: number; node: PMNode; el: HTMLElement; top: number; bottom: number }): boolean {
      type Piece = { pos: number; end: number; el: HTMLElement; text: boolean; top: number; bottom: number }
      type Cut = { pos: number; kind: 'block' | 'line'; at: number; el: HTMLElement } | 'overflow' | null
      type Cell = { nat: (y: number) => number; pieces: Piece[]; refs: (NoteSize & { y: number })[]; start: number; pages: number }
      const cells: Cell[] = []
      row.node.forEach((cellNode, off) => {
        const cellPos = row.pos + 1 + off
        const cellEl = view.nodeDOM(cellPos) as HTMLElement | null
        if (!(cellEl instanceof HTMLElement)) return
        const nat = (y: number) => natural(y, cellEl)
        const pieces: Piece[] = []
        const addPiece = (node: PMNode, pos: number) => {
          const name = node.type.name
          if (name === 'bulletList' || name === 'orderedList' || name === 'listItem') {
            node.forEach((child, o) => addPiece(child, pos + 1 + o))
            return
          }
          const el = view.nodeDOM(pos) as HTMLElement | null
          if (!(el instanceof HTMLElement)) return
          const r = el.getBoundingClientRect()
          pieces.push({ pos, end: pos + node.nodeSize, el, text: node.isTextblock, top: nat(r.top), bottom: nat(r.bottom) })
        }
        cellNode.forEach((child, o) => addPiece(child, cellPos + 1 + o))
        // Footnote references in this cell, placed with this cell's own spacers taken out.
        const refsHere = notes
          .filter((n) => n.pos > cellPos && n.pos < cellPos + cellNode.nodeSize)
          .map((n) => {
            try {
              return { ...n, y: nat(view.coordsAtPos(n.pos).top) }
            } catch {
              return null
            }
          })
          .filter((n): n is NoteSize & { y: number } => !!n)
        cells.push({ nat, pieces, refs: refsHere, start: pageStart, pages: 0 })
      })

      /** Where a cell's text must be cut so it ends above `limit`; null if it all fits. */
      const cutAt = (c: Cell, limit: number): Cut => {
        const p = c.pieces.find((x) => x.bottom > limit + 0.5)
        if (!p) return null
        const atTop = p.top <= c.start + 0.5
        if (p.top >= limit - 0.5) return { pos: p.pos, kind: 'block', at: p.top, el: p.el }
        const lines = p.text ? lineStarts(view, p.pos, p.end, c.nat) : []
        let j = lines.findIndex((l) => l.bottom > limit + 0.5)
        if (j > 0 && !atTop) {
          // Widow and orphan control, as for text outside tables.
          if (lines.length - j === 1 && lines.length > 2) j--
          if (j === 1 && lines.length > 1) j = 0
        }
        if (j > 0) return { pos: lines[j].pos, kind: 'line', at: (lines[j - 1].bottom + lines[j].top) / 2, el: p.el }
        if (!atTop) return { pos: p.pos, kind: 'block', at: p.top, el: p.el }
        // Taller than a page and can't be cut (a picture, a nested table, one huge line): let it run on.
        return 'overflow'
      }
      const cost = (list: { height: number }[], base: number) => list.reduce((a, n) => a + n.height, 0) + (base === 0 && list.length ? NOTE_SEPARATOR : 0)

      let active = cells
      let first = true
      let guard = 0
      while (active.length && guard++ < 200) {
        const base = noteH
        // The footnotes on this page depend on where the cuts fall, and the cuts on the room
        // the footnotes leave: settle it in a few rounds.
        let extra = 0
        let cuts: Cut[] = []
        let here: (NoteSize & { y: number })[] = []
        for (let round = 0; round < 4; round++) {
          cuts = active.map((c) => cutAt(c, c.start + contentH - base - extra))
          here = active.flatMap((c, k) => {
            const cut = cuts[k]
            const until = cut === null ? Infinity : cut === 'overflow' ? c.start + contentH : cut.at
            return c.refs.filter((n) => n.y >= c.start - 0.5 && n.y < until - 0.5)
          })
          const need = cost(here, base)
          if (Math.abs(need - extra) < 0.5) break
          extra = need
        }
        if (first) {
          first = false
          const nothingFits = cuts.every((cut, k) => cut !== null && cut !== 'overflow' && cut.at <= (active[k].pieces[0]?.top ?? cut.at) + 0.5)
          if (nothingFits && row.top > pageStart + 0.5) return false
        }
        take(here)
        const next: Cell[] = []
        active.forEach((c, k) => {
          const cut = cuts[k]
          if (cut === null) return
          if (cut === 'overflow') c.start += contentH
          else {
            wanted.push({ pos: cut.pos, kind: cut.kind, indent: indentOf(cut.el), cols: 0, h: fill(cut.at - c.start), cell: true })
            c.start = cut.at
          }
          c.pages++
          next.push(c)
        })
        if (!next.length) break
        noteH = 0
        pageNotes.push([])
        active = next
      }

      // The next row starts below the cells that reach the last page.
      const pages = Math.max(0, ...cells.map((c) => c.pages))
      const ends = cells.map((c) => ({ pages: c.pages, start: c.start, bottom: c.pieces.length ? c.pieces[c.pieces.length - 1].bottom : row.top }))
      const used = Math.max(0, ...ends.filter((e) => e.pages === pages).map((e) => e.bottom - e.start))
      const textBottom = Math.max(row.top, ...ends.map((e) => e.bottom))
      const pad = Math.max(0, row.bottom - textBottom)
      if (pages > 0) pageStart = row.bottom - used - pad
      return true
    }

    /** Lines of one paragraph across as many pages as it needs. */
    function splitLines(lines: Line[], top: number, bottom: number) {
      const n = lines.length
      // Boundary under line i: halfway between its bottom and the next line's top.
      const under = (i: number) => (i + 1 < n ? (lines[i].bottom + lines[i + 1].top) / 2 : bottom)
      let s = 0
      while (s < n) {
        // How many of the remaining lines fit on this page?
        let k = 0
        while (s + k < n && fits(under(s + k), notesFor(s, s + k + 1))) k++
        if (s + k === n) break
        const pageEmpty = (s === 0 ? top : lines[s].top) <= pageStart + 0.5
        if (k > 0) {
          if (s === 0 && k < 2) k = 0 // orphan: never one line alone at a page bottom
          else if (n - (s + k) < 2) k = Math.max(s === 0 ? 2 : 1, n - s - 2) // widow
          if (s + k >= n) k = 0
        }
        if (k === 0 && pageEmpty) k = 1 // a line taller than the page
        if (k === 0) {
          if (s === 0) newPage({ pos: u.pos, kind: 'block', indent: indentOf(u.el), cols: 0 }, top)
          else newPage({ pos: lines[s].pos, kind: 'line', indent: indentOf(u.el), cols: 0 }, lines[s].top)
          continue
        }
        take(notesFor(s, s + k))
        s += k
        if (s < n) newPage({ pos: lines[s].pos, kind: 'line', indent: indentOf(u.el), cols: 0 }, (lines[s - 1].bottom + lines[s].top) / 2)
      }
      take(notesFor(s, n))
      overflow(bottom)
      function notesFor(a: number, b: number) {
        const from = lines[a].pos
        const to = b < n ? lines[b].pos : u.end
        return notesIn(a === 0 ? u.pos : from, to)
      }
    }
  }

  /** A block taller than a page runs on into the next ones. */
  function overflow(bottom: number) {
    while (bottom - pageStart > contentH + 0.5) {
      pageStart += contentH
      noteH = 0
      pageNotes.push([])
    }
  }

  const sig = wanted.map((w) => `${w.kind}${w.cell ? 'c' : ''}${w.pos}:${w.h}:${Math.round(w.indent)}`).join(',')
  onLayout({ pages: pageNotes.length, notes: pageNotes })
  if (sig === pageKey.getState(view.state)?.sig) return false
  const decos = wanted.map((w) => Decoration.widget(w.pos, () => spacerDom(w, g), { side: -1, key: `ps-${w.kind}${w.cell ? 'c' : ''}-${w.pos}-${w.h}-${Math.round(w.indent)}`, ignoreSelection: true }))
  view.dispatch(view.state.tr.setMeta(pageKey, { decos: DecorationSet.create(view.state.doc, decos), sig }).setMeta('addToHistory', false))
  return true
}

function spacerDom(w: Spacer, g: PageGeometry): HTMLElement {
  const gap = document.createElement('div')
  gap.className = 'page-gap'
  gap.style.bottom = `${g.marginTop}px`
  gap.style.height = `${PAGE_GAP}px`
  let el: HTMLElement
  if (w.kind === 'row') {
    el = document.createElement('tr')
    const td = document.createElement('td')
    td.colSpan = Math.max(1, w.cols)
    td.appendChild(gap)
    el.appendChild(td)
  } else {
    el = document.createElement(w.kind === 'line' ? 'span' : 'div')
    el.appendChild(gap)
  }
  if (w.cell) {
    // The cell's borders would run on through the bottom and top margins: cover them.
    // Printed, the cut is a block filling the rest of the sheet, then a page break.
    const part = (cls: string) => el.appendChild(document.createElement('div')).classList.add(cls)
    part('cell-cover')
    part('cell-pre')
    part('cell-post')
    el.appendChild(gap)
    el.style.setProperty('--mb', `${g.marginBottom}px`)
    el.style.setProperty('--pre', `${Math.max(0, w.h - PAGE_GAP - g.marginTop - CELL_PRINT_SLACK)}px`)
  }
  el.className = `page-spacer ${w.kind}${w.cell ? ' cell' : ''}`
  el.contentEditable = 'false'
  el.style.height = `${w.h}px`
  el.style.setProperty('--indent', `${w.indent}px`)
  el.style.setProperty('--top', `${g.marginTop}px`)
  return el
}

type Line = { pos: number; top: number; bottom: number }

/** The lines of a textblock: where each starts, and its top and bottom. */
function lineStarts(view: EditorView, from: number, end: number, natural: (y: number) => number): Line[] {
  const start = from + 1
  const stop = end - 1
  if (stop <= start) return []
  const at = (p: number) => {
    const c = view.coordsAtPos(p, 1)
    return { top: natural(c.top), bottom: natural(c.bottom) }
  }
  const lines: Line[] = []
  let p = start
  let cur = at(p)
  while (p < stop && lines.length < 5000) {
    // Find the first position below this line by doubling, then bisecting.
    let step = 1
    let lo = p
    let hi = -1
    while (lo + step <= stop) {
      if (at(lo + step).top > cur.bottom - 1) {
        hi = lo + step
        break
      }
      lo += step
      step *= 2
    }
    // The doubling can overshoot the end with a line still to come: probe the end itself.
    if (hi === -1 && lo < stop && at(stop).top > cur.bottom - 1) hi = stop
    let bottom = cur.bottom
    if (hi === -1) {
      for (let q = p; q <= stop; q++) bottom = Math.max(bottom, at(q).bottom)
      lines.push({ pos: p, top: cur.top, bottom })
      break
    }
    while (hi - lo > 1) {
      const mid = (lo + hi) >> 1
      if (at(mid).top > cur.bottom - 1) hi = mid
      else lo = mid
    }
    lines.push({ pos: p, top: cur.top, bottom })
    p = hi
    cur = at(p)
  }
  return lines
}

// ------------------------------------------------------------------ search

export interface SearchState {
  query: string
  matchCase: boolean
  matches: { from: number; to: number }[]
  current: number
}

export const searchKey = new PluginKey<SearchState>('search')

function findMatches(state: EditorState, query: string, matchCase: boolean) {
  const out: { from: number; to: number }[] = []
  if (!query) return out
  const q = matchCase ? query : query.toLowerCase()
  state.doc.descendants((node, pos) => {
    if (!node.isTextblock) return true
    let text = ''
    node.forEach((child) => {
      text += child.isText ? child.text : '\ufffc'.repeat(child.nodeSize)
    })
    const hay = matchCase ? text : text.toLowerCase()
    let i = hay.indexOf(q)
    while (i !== -1) {
      out.push({ from: pos + 1 + i, to: pos + 1 + i + q.length })
      i = hay.indexOf(q, i + Math.max(1, q.length))
    }
    return false
  })
  return out
}

export const Search = Extension.create({
  name: 'search',
  addProseMirrorPlugins() {
    return [
      new Plugin<SearchState>({
        key: searchKey,
        state: {
          init: () => ({ query: '', matchCase: false, matches: [], current: -1 }),
          apply(tr, prev, _old, state) {
            const meta = tr.getMeta(searchKey) as Partial<SearchState> | undefined
            if (!meta && !tr.docChanged) return prev
            const next = { ...prev, ...meta }
            if (meta?.query !== undefined || meta?.matchCase !== undefined || tr.docChanged) {
              next.matches = findMatches(state, next.query, next.matchCase)
              if (meta?.current === undefined) {
                const head = state.selection.from
                const idx = next.matches.findIndex((m) => m.from >= head)
                next.current = next.matches.length ? (idx === -1 ? 0 : idx) : -1
              }
            }
            next.current = next.matches.length ? Math.min(Math.max(next.current, 0), next.matches.length - 1) : -1
            return next
          },
        },
        props: {
          decorations(state) {
            const s = searchKey.getState(state)
            if (!s || !s.matches.length) return null
            return DecorationSet.create(
              state.doc,
              s.matches.map((m, i) => Decoration.inline(m.from, m.to, { class: i === s.current ? 'search-match current' : 'search-match' })),
            )
          },
        },
      }),
    ]
  },
})
