import { Extension, Node, mergeAttributes } from '@tiptap/core'
import { Plugin, PluginKey, EditorState, type Transaction } from '@tiptap/pm/state'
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
/** The kind of list item the cursor is in, the innermost one: a bullet or number, or a checklist item. */
function listItemType(editor: { state: EditorState }): 'listItem' | 'taskItem' | null {
  const { $from } = editor.state.selection
  for (let d = $from.depth; d > 0; d--) {
    const n = $from.node(d).type.name
    if (n === 'listItem' || n === 'taskItem') return n
  }
  return null
}

/** Containers whose blocks are laid out (and broken across pages) one by one. */
const OPENED = new Set(['bulletList', 'orderedList', 'listItem', 'taskList', 'taskItem', 'blockquote'])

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
            renderHTML: (a) => (a.indent ? { 'data-indent': a.indent, style: `margin-left:${a.indent * 0.5}in;--ind:${a.indent * 0.5}in` } : {}),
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
          const item = listItemType(editor)
          if (item) return chain().sinkListItem(item).run()
          return chain().command(update((a) => ({ indent: Math.min(8, (a.indent || 0) + 1) }))).run()
        },
      outdent:
        () =>
        ({ editor, chain }) => {
          const item = listItemType(editor)
          if (item) return chain().liftListItem(item).run()
          return chain().command(update((a) => (a.indent ? { indent: a.indent - 1 } : null))).run()
        },
    }
  },

  addKeyboardShortcuts() {
    return {
      Tab: ({ editor }) => {
        if (editor.isActive('table')) return false // move between cells
        const item = listItemType(editor)
        if (item) return editor.commands.sinkListItem(item) || true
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

// ------------------------------------------------------------------ sections

/** Page size and margins, in inches. */
export interface PageProps {
  width: number
  height: number
  marginTop: number
  marginRight: number
  marginBottom: number
  marginLeft: number
}

const PAGE_KEYS = ['width', 'height', 'marginTop', 'marginRight', 'marginBottom', 'marginLeft'] as const
const PAGE_DEFAULTS: PageProps = { width: 8.5, height: 11, marginTop: 1, marginRight: 1, marginBottom: 1, marginLeft: 1 }

export type SectionStart = 'nextPage' | 'continuous'

/**
 * The end of a section. It holds the page setup of the section it ends (the
 * last section's is the document's own) and how the next section starts.
 */
export const SectionBreak = Node.create({
  name: 'sectionBreak',
  group: 'section',
  atom: true,
  selectable: true,
  addAttributes() {
    const attrs: Record<string, any> = Object.fromEntries(
      PAGE_KEYS.map((k) => [
        k,
        {
          default: PAGE_DEFAULTS[k],
          parseHTML: (el: HTMLElement) => numAttr(el.getAttribute(`data-${k}`)) ?? PAGE_DEFAULTS[k],
          renderHTML: (a: any) => ({ [`data-${k}`]: a[k] }),
        },
      ]),
    )
    attrs.start = {
      default: 'nextPage',
      parseHTML: (el: HTMLElement) => (el.getAttribute('data-start') === 'continuous' ? 'continuous' : 'nextPage'),
      renderHTML: (a: any) => ({ 'data-start': a.start }),
    }
    // The headers, footers and page numbering of the section it ends (see SectionHF).
    for (const k of HF_KEYS) {
      attrs[k] = {
        default: HF_DEFAULTS[k],
        parseHTML: (el: HTMLElement) => {
          const v = el.getAttribute(`data-${k}`)
          if (v === null) return HF_DEFAULTS[k]
          try {
            return JSON.parse(v)
          } catch {
            return HF_DEFAULTS[k]
          }
        },
        renderHTML: (a: any) => (a[k] === HF_DEFAULTS[k] ? {} : { [`data-${k}`]: JSON.stringify(a[k]) }),
      }
    }
    return attrs
  },
  parseHTML: () => [{ tag: 'div[data-section-break]' }],
  renderHTML: ({ node, HTMLAttributes }) => [
    'div',
    mergeAttributes(HTMLAttributes, { 'data-section-break': '', class: 'section-break' }),
    ['span', {}, node.attrs.start === 'continuous' ? 'Section Break (Continuous)' : 'Section Break (Next Page)'],
  ],
})

/** Text set in newspaper columns: a section of its own in Word, with continuous breaks around it. */
export const Columns = Node.create({
  name: 'columns',
  group: 'section',
  content: 'block+',
  defining: true,
  addAttributes: () => ({
    count: {
      default: 2,
      parseHTML: (el) => Math.min(6, Math.max(1, Number(el.getAttribute('data-count')) || 2)),
      renderHTML: (a) => ({ 'data-count': a.count }),
    },
    space: {
      default: 0.5,
      parseHTML: (el) => numAttr(el.getAttribute('data-space')) ?? 0.5,
      renderHTML: (a) => ({ 'data-space': a.space }),
    },
  }),
  parseHTML: () => [{ tag: 'div[data-columns]' }],
  renderHTML: ({ node, HTMLAttributes }) => [
    'div',
    mergeAttributes(HTMLAttributes, { 'data-columns': '', class: 'columns', style: `column-count:${node.attrs.count};column-gap:${node.attrs.space}in` }),
    0,
  ],
})

export interface Section {
  page: PageProps
  /** Where its content starts and ends (the section break that ends it is not included). */
  from: number
  to: number
  start: SectionStart
  /** The section break that ends it; null for the last section. */
  breakPos: number | null
}

export const pageOfAttrs = (a: Record<string, any>): PageProps =>
  Object.fromEntries(PAGE_KEYS.map((k) => [k, Number.isFinite(a[k]) && (a[k] > 0 || k.startsWith('margin')) ? a[k] : PAGE_DEFAULTS[k]])) as unknown as PageProps

/**
 * A section's own headers, footers and page numbering. A header or footer kind
 * ('default', 'first', 'even') missing from the map is linked to the previous
 * section's, as in Word. Section breaks carry these for the section they end;
 * the document's attributes hold the last section's.
 */
export interface SectionHF {
  headers: Record<string, any> | null
  footers: Record<string, any> | null
  titlePage: boolean
  /** Page numbering restarts at this number; null continues from the previous section. */
  pageStart: number | null
  /** decimal, lowerRoman, upperRoman, lowerLetter or upperLetter; null is decimal. */
  pageFormat: string | null
}
export const HF_KEYS = ['headers', 'footers', 'titlePage', 'pageStart', 'pageFormat'] as const
export const HF_DEFAULTS: SectionHF = { headers: null, footers: null, titlePage: false, pageStart: null, pageFormat: null }

/** Section k's headers, footers and numbering (k as in sectionsOf). */
export function sectionHF(doc: PMNode, k: number): SectionHF {
  const secs = sectionsOf(doc, PAGE_DEFAULTS as PageProps)
  const at = secs[Math.min(k, secs.length - 1)].breakPos
  const a = at === null ? doc.attrs : doc.nodeAt(at)?.attrs ?? {}
  return Object.fromEntries(HF_KEYS.map((key) => [key, a[key] ?? HF_DEFAULTS[key]])) as unknown as SectionHF
}

/** Changes section k's headers, footers or numbering. */
export function setSectionHF(tr: Transaction, k: number, patch: Partial<SectionHF>): Transaction {
  const secs = sectionsOf(tr.doc, PAGE_DEFAULTS as PageProps)
  const at = secs[Math.min(k, secs.length - 1)].breakPos
  for (const [key, value] of Object.entries(patch)) {
    if (at === null) tr.setDocAttribute(key, value)
    else tr.setNodeAttribute(at, key, value)
  }
  return tr
}

/** A page number written in a section's format. */
export function formatPageNumber(n: number, fmt: string | null): string {
  const letters = (k: number) => {
    // Word: a..z, then aa..zz, then aaa...
    const c = String.fromCharCode(97 + ((k - 1) % 26))
    return c.repeat(Math.floor((k - 1) / 26) + 1)
  }
  const roman = (k: number) => {
    const t: [number, string][] = [[1000, 'm'], [900, 'cm'], [500, 'd'], [400, 'cd'], [100, 'c'], [90, 'xc'], [50, 'l'], [40, 'xl'], [10, 'x'], [9, 'ix'], [5, 'v'], [4, 'iv'], [1, 'i']]
    let out = ''
    for (const [v, r] of t) while (k >= v) (out += r), (k -= v)
    return out
  }
  if (n < 1 && fmt && fmt !== 'decimal') return String(n)
  switch (fmt) {
    case 'lowerRoman':
      return roman(n)
    case 'upperRoman':
      return roman(n).toUpperCase()
    case 'lowerLetter':
      return letters(n)
    case 'upperLetter':
      return letters(n).toUpperCase()
    default:
      return String(n)
  }
}

/** The document's sections, in order: each ends at a top-level section break, the last one at the end (with `last` as its page setup). */
export function sectionsOf(doc: PMNode, last: PageProps): Section[] {
  const out: Section[] = []
  let from = 0
  let start: SectionStart = 'nextPage'
  doc.forEach((node, off) => {
    if (node.type.name !== 'sectionBreak') return
    out.push({ page: pageOfAttrs(node.attrs), from, to: off, start, breakPos: off })
    from = off + node.nodeSize
    start = node.attrs.start === 'continuous' ? 'continuous' : 'nextPage'
  })
  out.push({ page: last, from, to: doc.content.size, start, breakPos: null })
  return out
}

/** The name of the printed page size for a page (used only when sizes differ). */
export const pageName = (p: { width: number; height: number }) => `sz-${Math.round(p.width * 100)}-${Math.round(p.height * 100)}`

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

/** A page's size and margins in CSS px (96 per inch). */
export interface PageGeometry {
  width: number
  height: number
  marginTop: number
  marginRight: number
  marginBottom: number
  marginLeft: number
}

export const toPx = (p: PageProps): PageGeometry => ({
  width: p.width * 96,
  height: p.height * 96,
  marginTop: p.marginTop * 96,
  marginRight: p.marginRight * 96,
  marginBottom: p.marginBottom * 96,
  marginLeft: p.marginLeft * 96,
})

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
  /** Each page's size and margins (px), and how far down the paper it starts, gaps left out. */
  geoms: (PageGeometry & { top: number })[]
  /** The section (as in sectionsOf) each page starts in: its headers and numbering apply. */
  secs: number[]
}

/** Where a document's pages differ in width, size or side margins. */
export interface SectionLook {
  /** Width of the paper: the widest page. */
  width: number
  /** Printed pages differ in size, so each needs a named @page. */
  named: boolean
  sizes: PageProps[]
}

export function sectionLook(doc: PMNode, last: PageProps): SectionLook {
  const secs = sectionsOf(doc, last)
  const sizes: PageProps[] = []
  for (const s of secs) if (!sizes.some((z) => z.width === s.page.width && z.height === s.page.height)) sizes.push(s.page)
  return { width: Math.max(...secs.map((s) => s.page.width)) * 96, named: sizes.length > 1, sizes }
}

/**
 * Gives the blocks of each section its own side margins. The editor's text
 * area is that of the last section; blocks of a section whose margins or width
 * differ are moved in or out by the difference. Where page sizes differ, each
 * block also names its printed page size.
 */
function sectionDecorations(doc: PMNode, last: PageProps): DecorationSet {
  const secs = sectionsOf(doc, last)
  if (secs.length === 1) return DecorationSet.empty
  const named = sectionLook(doc, last).named
  const L = toPx(last)
  const right = L.width - L.marginRight
  const decos: Decoration[] = []
  for (const s of secs) {
    const g = toPx(s.page)
    const dl = g.marginLeft - L.marginLeft
    const dr = right - (g.width - g.marginRight)
    const styles: string[] = []
    const classes: string[] = []
    if (Math.abs(dl) > 0.01 || Math.abs(dr) > 0.01) {
      classes.push('sec')
      styles.push(`--dl:${dl}px`, `--dr:${dr}px`)
    }
    if (named) styles.push(`page:${pageName(s.page)}`)
    if (!styles.length) continue
    const end = s.breakPos === null ? s.to : s.breakPos + 1
    doc.nodesBetween(s.from, end, (node, pos) => {
      if (pos >= s.from && pos < end) decos.push(Decoration.node(pos, pos + node.nodeSize, { class: classes.join(' '), style: styles.join(';') }))
      return false
    })
  }
  return DecorationSet.create(doc, decos)
}

/**
 * Lays the document out as separate pages, like Word's Print Layout.
 * Measures each block and inserts a spacer where a page ends: before a block,
 * between two lines of a paragraph, or between two table rows. A table row
 * that reaches past the page end is split inside its cells, as Word allows by
 * default, each cell going on at the top of the next page; a row kept together
 * moves to the next page whole unless it is taller than a page. Paragraphs keep
 * at least two lines on each page (widow and orphan control), and each page
 * keeps room at its bottom for the footnotes referenced on it. Each section
 * has its own page size and margins; text in columns fills the columns of a
 * page before going on to the next one.
 */
export function createPagination(
  /** The last section's page setup (the document's own). */
  getPage: () => PageProps,
  getZoom: () => number,
  getNotes: () => NoteSize[],
  onLayout: (info: PageInfo) => void,
  /** Pageless view: one continuous sheet, no page breaks. */
  getPageless: () => boolean = () => false,
) {
  return Extension.create({
    name: 'pagination',
    addProseMirrorPlugins() {
      let cache: { doc: PMNode; key: string; decos: DecorationSet } | null = null
      return [
        new Plugin({
          props: {
            decorations: (state) => {
              const page = getPage()
              const key = JSON.stringify(page)
              if (cache?.doc !== state.doc || cache.key !== key) cache = { doc: state.doc, key, decos: sectionDecorations(state.doc, page) }
              return cache.decos
            },
          },
        }),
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
                const changed = getPageless() ? pageless(view, getPage(), getZoom(), getNotes(), onLayout) : layout(view, getPage(), getZoom(), getNotes(), onLayout)
                if (changed) schedule(true)
              })
            }
            const onLoad = (e: Event) => {
              if ((e.target as HTMLElement).tagName === 'IMG') schedule()
            }
            const relayout = () => {
              // The page setup may have changed: draw the section margins again first.
              if (!view.isDestroyed) view.dispatch(view.state.tr.setMeta('addToHistory', false))
              schedule()
            }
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

/**
 * cell: a cut inside a table cell, whose borders must stop at the page margins.
 * mt, mb: the next page's top margin and this page's bottom margin; sw: this page's width.
 * page: the printed page size that follows, where sizes differ.
 */
/** Header rows of a table, drawn again at the top of a page the table goes on to. */
type Repeat = { html: string; h: number; left: number; hash: number }
type Spacer = {
  pos: number
  h: number
  kind: 'block' | 'line' | 'row'
  indent: number
  cols: number
  cell?: boolean
  mt: number
  mb: number
  sw: number
  page?: string
  /** Room kept under the top margin for repeated header rows... */
  rh?: number
  /** ...and the rows themselves, on one spacer of the page. */
  rep?: Repeat
}

const hashOf = (str: string) => {
  let h = 0
  for (let i = 0; i < str.length; i++) h = (Math.imul(h, 31) + str.charCodeAt(i)) | 0
  return h
}

/**
 * Pageless view: the document is one sheet as long as its text, with the first
 * page's margins and its footnotes at the end.
 */
function pageless(view: EditorView, lastPage: PageProps, zoom: number, notes: NoteSize[], onLayout: (info: PageInfo) => void): boolean {
  if (!view.dom.isConnected) return false
  const g = toPx(sectionsOf(view.state.doc, lastPage)[0].page)
  const text = view.dom.getBoundingClientRect().height / zoom
  const noteH = notes.length ? NOTE_SEPARATOR + notes.reduce((a, n) => a + n.height, 0) : 0
  onLayout({ pages: 1, notes: [notes.map((n) => n.pos)], geoms: [{ ...g, height: g.marginTop + text + noteH + g.marginBottom, top: 0 }], secs: [0] })
  if (pageKey.getState(view.state)?.sig === 'pageless') return false
  view.dispatch(view.state.tr.setMeta(pageKey, { decos: DecorationSet.empty, sig: 'pageless' }).setMeta('addToHistory', false))
  return true
}

function layout(view: EditorView, lastPage: PageProps, zoom: number, notes: NoteSize[], onLayout: (info: PageInfo) => void): boolean {
  if (!view.dom.isConnected) return false
  const doc = view.state.doc
  const secs = sectionsOf(doc, lastPage).map((s) => ({ ...s, g: toPx(s.page) }))
  const named = sectionLook(doc, lastPage).named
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
  const indentOf = (el: HTMLElement) => (el.getBoundingClientRect().left - box.left) / zoom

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

  // Layout units: top-level blocks, list paragraphs, tables, section breaks, columns, and the endnotes block.
  type Unit = { pos: number; end: number; el: HTMLElement; kind: 'block' | 'text' | 'table' | 'break' | 'section' | 'columns' }
  const units: Unit[] = []
  const add = (node: PMNode, pos: number) => {
    const name = node.type.name
    if (OPENED.has(name)) {
      node.forEach((child, off) => add(child, pos + 1 + off))
      return
    }
    const el = view.nodeDOM(pos) as HTMLElement | null
    if (!(el instanceof HTMLElement)) return
    const kind =
      name === 'pageBreak' ? 'break' : name === 'sectionBreak' ? 'section' : name === 'columns' ? 'columns' : name === 'table' ? 'table' : node.isTextblock ? 'text' : 'block'
    units.push({ pos, end: pos + node.nodeSize, el, kind })
  }
  doc.forEach((node, offset) => add(node, offset))
  const endnotes = view.dom.querySelector<HTMLElement>(':scope > .endnotes')
  if (endnotes) units.push({ pos: doc.content.size, end: doc.content.size, el: endnotes, kind: 'block' })

  // The section being laid out, and the page being filled (which keeps the
  // geometry of the section it started in, when a continuous one begins on it).
  let sec = 0
  let secG = secs[0].g
  let cur = secG
  let contentH = cur.height - cur.marginTop - cur.marginBottom
  const pages: PageGeometry[] = [cur]
  const pageSecs: number[] = [0]
  const wanted: Spacer[] = []
  const pageNotes: number[][] = [[]]
  let pageStart = 0
  let noteH = 0
  const fill = (used: number, next: PageGeometry) => Math.max(0, Math.round(contentH - used)) + cur.marginBottom + PAGE_GAP + next.marginTop
  const spacer = (s: Pick<Spacer, 'pos' | 'kind' | 'indent' | 'cols' | 'cell' | 'rh' | 'rep'>, used: number, next = secG): Spacer => ({
    ...s,
    h: fill(used, next) + (s.rh ?? 0),
    mt: next.marginTop,
    mb: cur.marginBottom,
    sw: cur.width,
    page: named && s.kind === 'block' && !s.cell ? pageName({ width: next.width / 96, height: next.height / 96 }) : undefined,
  })
  const startPage = (next: PageGeometry) => {
    pageSecs.push(sec)
    cur = next
    contentH = cur.height - cur.marginTop - cur.marginBottom
    noteH = 0
    pageNotes.push([])
    pages.push(cur)
  }
  const noteCost = (list: { height: number }[]) => list.reduce((a, n) => a + n.height, 0) + (noteH === 0 && list.length ? NOTE_SEPARATOR : 0)
  const fits = (bottom: number, list: { height: number }[]) => bottom - pageStart + noteH + noteCost(list) <= contentH + 0.5
  const take = (list: (NoteSize & { y: number })[]) => {
    noteH += noteCost(list)
    pageNotes[pageNotes.length - 1].push(...list.map((n) => n.pos))
  }
  const newPage = (s: Pick<Spacer, 'pos' | 'kind' | 'indent' | 'cols' | 'rh' | 'rep'>, at: number, next = secG) => {
    wanted.push(spacer(s, at - pageStart, next))
    // Repeated header rows take the top of the new page.
    pageStart = at - (s.rh ?? 0)
    startPage(next)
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
    if (u.kind === 'section') {
      const i = secs.findIndex((s) => s.breakPos === u.pos)
      if (i < 0) continue
      sec = i + 1
      const next = secs[sec].g
      // A continuous section goes on on the same page, unless its paper differs.
      const turn = secs[sec].start === 'nextPage' || next.width !== cur.width || next.height !== cur.height
      secG = next
      if (turn) newPage({ pos: u.end, kind: 'block', indent: 0, cols: 0 }, bottom, next)
      continue
    }
    if (u.kind === 'columns') {
      layoutColumns(u, top, bottom)
      continue
    }
    const own = notesIn(u.pos, u.end)
    if (fits(bottom, own)) {
      take(own)
      continue
    }
    const empty = top <= pageStart + 0.5
    if (u.kind === 'text') {
      const lines = lineStarts(view, u.pos, u.end, atNatural(view, natural))
      if (lines.length > 1) {
        splitLines(lines, top, bottom)
        continue
      }
    }
    if (u.kind === 'table') {
      const rows: { pos: number; node: PMNode; el: HTMLElement; top: number; bottom: number }[] = []
      const table = doc.nodeAt(u.pos)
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
        // Header rows (the rows at the top made only of header cells) repeat on each
        // page the table goes on to, as Word's "Repeat as header row" does.
        let heads = 0
        while (heads < rows.length && rows[heads].node.childCount && allHeader(rows[heads].node)) heads++
        const tableEl = u.el.matches('table') ? u.el : u.el.querySelector<HTMLElement>('table')
        const repeat = heads > 0 && heads < rows.length && tableEl ? headerClone(tableEl, rows.slice(0, heads), rows[heads].top - rows[0].top, tableEl.getBoundingClientRect().width / zoom, zoom) : null
        /** The header rows to repeat above row `i` on a new page, if any; `left` is the table's left from the spacer's. */
        const repFor = (i: number, left: number): Repeat | undefined =>
          repeat && i >= heads && repeat.h < contentH / 2 ? { ...repeat, left } : undefined
        const before = (i: number, at: number) => {
          if (i === 0) return newPage({ pos: u.pos, kind: 'block', indent: indentOf(u.el), cols: 0 }, top)
          const rep = repFor(i, 0)
          newPage({ pos: rows[i].pos, kind: 'row', indent: indentOf(u.el), cols, rh: rep?.h, rep }, at)
        }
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
          if (splitRow(row, (left) => repFor(i, left))) return overflow(rowBottom)
          // Nothing of it fits on this page: start it on the next one.
          before(i, row.top)
          if (fits(rowBottom, list)) return place()
          splitRow(row, (left) => repFor(i, left))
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
    function splitRow(row: { pos: number; node: PMNode; el: HTMLElement; top: number; bottom: number }, repAt: (left: number) => Repeat | undefined): boolean {
      const tableLeft = indentOf(row.el.closest('table') ?? row.el)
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
        for (const p of blockPieces(view, cellNode, cellPos)) {
          const r = p.el.getBoundingClientRect()
          pieces.push({ ...p, top: nat(r.top), bottom: nat(r.bottom) })
        }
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
        const lines = p.text ? lineStarts(view, p.pos, p.end, atNatural(view, c.nat)) : []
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
        // Header rows repeat above the cut cells, unless one of them runs on uncut.
        const rh = cuts.includes('overflow') ? 0 : (repAt(0)?.h ?? 0)
        let drawn = false
        active.forEach((c, k) => {
          const cut = cuts[k]
          if (cut === null) return
          if (cut === 'overflow') c.start += contentH
          else {
            const indent = indentOf(cut.el)
            const rep = rh && !drawn ? repAt(tableLeft - indent) : undefined
            if (rep) drawn = true
            wanted.push(spacer({ pos: cut.pos, kind: cut.kind, indent, cols: 0, cell: true, rh: rh || undefined, rep }, cut.at - c.start))
            c.start = cut.at - rh
          }
          c.pages++
          next.push(c)
        })
        if (!next.length) break
        startPage(secG)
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

  /**
   * Text in columns: each page takes what fills its columns, read down one
   * column and on into the next, and a spacer spanning the columns ends the
   * page. The browser balances the columns of each page; a page that is full
   * comes out the same, and the last one is balanced, as Word does at the end
   * of a continuous section.
   */
  function layoutColumns(u: Unit, top: number, bottom: number) {
    const node = doc.nodeAt(u.pos)
    if (!node) return
    const n = Math.min(6, Math.max(1, Number(node.attrs.count) || 1))
    const er = u.el.getBoundingClientRect()
    const colOf = (x: number) => Math.min(n - 1, Math.max(0, Math.floor(((x - er.left) / Math.max(1, er.width)) * n)))
    // The spanning spacers already in place split the columns into one set per page.
    const own = Array.from(u.el.querySelectorAll<HTMLElement>('.page-spacer')).filter((s) => !s.classList.contains('cell') && s.parentElement?.closest('.columns') === u.el)
    const spanTops = own.map((s) => s.getBoundingClientRect().top)
    const placed = new Map(own.map((s) => [s.dataset.at ?? '', natural(s.getBoundingClientRect().top)]))
    /** A point as one number that grows in reading order: set, then column, then height. */
    const at = (x: number, y: number) => spanTops.filter((t) => t <= y + 0.5).length * 1e9 + colOf(x) * 1e7
    const atPos = (p: number) => {
      const c = view.coordsAtPos(p, 1)
      const b = at(c.left + 1, c.top)
      return { top: b + natural(c.top), bottom: b + natural(c.bottom) }
    }
    const lane = (v: number) => Math.floor(v / 1e7)

    // What a column holds, in reading order: lines of text, and blocks that can't be cut.
    type Item = { pos: number; block: number; first: boolean; top: number; vis: number; adv: number; brk: boolean }
    const raw: { pos: number; block: number; first: boolean; top: number; bottom: number; lh: number; end: number | null; mb: number; brk: boolean }[] = []
    for (const p of blockPieces(view, node, u.pos)) {
      const cs = getComputedStyle(p.el)
      const mb = parseFloat(cs.marginBottom) || 0
      const rects = Array.from(p.el.getClientRects())
      if (!rects.length) continue
      const vr = (r: DOMRect, edge: number) => at(r.left + 1, r.top) + natural(edge)
      const last = rects[rects.length - 1]
      const lines = p.text ? lineStarts(view, p.pos, p.end, atPos) : []
      if (lines.length) {
        const lh = parseFloat(cs.lineHeight)
        lines.forEach((l, i) =>
          raw.push({
            pos: l.pos,
            block: p.pos,
            first: i === 0,
            top: l.top,
            bottom: l.bottom,
            lh: Number.isFinite(lh) ? lh : (l.bottom - l.top) * 1.2,
            end: i === lines.length - 1 ? vr(last, last.bottom) : null,
            mb,
            brk: false,
          }),
        )
      } else {
        const t = vr(rects[0], rects[0].top)
        const h = (rects[0].bottom - rects[0].top) / zoom
        raw.push({ pos: p.pos, block: p.pos, first: true, top: t, bottom: t + h, lh: h, end: t + h, mb, brk: p.brk })
      }
    }
    const items: Item[] = raw.map((it, i) => {
      const nx = raw[i + 1]
      const vis = it.end !== null ? it.end - it.top : Math.max(it.bottom - it.top, it.lh)
      // How far down the next item starts, measured where both sit in one column.
      const adv = nx && lane(nx.top) === lane(it.top) ? nx.top - it.top : it.end !== null ? it.end - it.top + it.mb : Math.max(it.bottom - it.top, it.lh)
      return { pos: it.pos, block: it.block, first: it.first, top: it.top, vis, adv, brk: it.brk }
    })
    if (!items.length) {
      overflow(bottom)
      return
    }
    /** How many items from s fill n columns of height h. */
    const fitCount = (s: number, h: number) => {
      let col = 0
      let used = 0
      let i = s
      for (; i < items.length; i++) {
        if (used + items[i].vis > h + 0.5) {
          // On into the next column, unless it can't fit even at a column's top.
          if (used === 0 || ++col === n) break
          used = 0
          if (items[i].vis > h + 0.5) break
        }
        used += items[i].adv
        // A page break ends the page's columns after it.
        if (items[i].brk) return i - s + 1
      }
      return i - s
    }
    /** The height the browser will balance k items from s into. */
    const balanced = (s: number, k: number, h: number) => {
      let lo = 0
      let hi = h
      for (let i = 0; i < 24; i++) {
        const mid = (lo + hi) / 2
        if (fitCount(s, mid) >= k) hi = mid
        else lo = mid
      }
      return hi
    }
    const startOf = (i: number) => (i >= items.length ? u.end : items[i].first ? items[i].block : items[i].pos)

    let s = 0
    let chunkTop = top
    let guard = 0
    while (s < items.length && guard++ < 1000) {
      let extra = 0
      let k = 0
      let room = 0
      let here: (NoteSize & { y: number })[] = []
      for (let round = 0; round < 4; round++) {
        room = contentH - (chunkTop - pageStart) - noteH - extra
        k = fitCount(s, room)
        here = notesIn(s === 0 ? u.pos : startOf(s), startOf(s + k))
        const need = noteCost(here)
        if (Math.abs(need - extra) < 0.5) break
        extra = need
      }
      if (k === 0) {
        if (s === 0 && chunkTop > pageStart + 0.5) {
          // Not even a line fits below what is on this page: the columns start on the next one.
          newPage({ pos: u.pos, kind: 'block', indent: indentOf(u.el), cols: 0 }, top)
          chunkTop = top
          continue
        }
        // Too tall for any page: it goes on its own page and runs on past its end.
        k = 1
        here = notesIn(s === 0 ? u.pos : startOf(s), startOf(s + 1))
      }
      if (s + k >= items.length) {
        take(here)
        // A page break at the very end: what follows the columns starts a new page.
        if (items[items.length - 1].brk) {
          overflow(bottom)
          newPage({ pos: u.end, kind: 'block', indent: 0, cols: 0 }, bottom)
          return
        }
        break
      }
      take(here)
      const it = items[s + k]
      const kind = it.first ? 'block' : 'line'
      const pos = startOf(s + k)
      const seen = placed.get(`${kind}${pos}`)
      const h = seen !== undefined && seen >= chunkTop ? seen - chunkTop : balanced(s, k, Math.max(room, items[s].vis))
      newPage({ pos, kind, indent: indentOf(u.el), cols: 0 }, chunkTop + h)
      chunkTop = pageStart
      s += k
    }
    overflow(bottom)
  }

  /** A block taller than a page runs on into the next ones. */
  function overflow(bottom: number) {
    while (bottom - pageStart > contentH + 0.5) {
      pageStart += contentH
      startPage(secG)
    }
  }

  const keyOf = (w: Spacer) =>
    `${w.kind}${w.cell ? 'c' : ''}-${w.pos}-${w.h}-${Math.round(w.indent)}-${w.mt}-${w.mb}-${w.sw}-${w.page ?? ''}-${w.rh ?? 0}-${w.rep ? `${w.rep.hash}:${Math.round(w.rep.left)}` : ''}`
  const sig = wanted.map(keyOf).join(',')
  let y = 0
  const geoms = pages.map((g) => {
    const out = { ...g, top: y }
    y += g.height
    return out
  })
  onLayout({ pages: pages.length, notes: pageNotes, geoms, secs: pageSecs })
  if (sig === pageKey.getState(view.state)?.sig) return false
  const decos = wanted.map((w) =>
    Decoration.widget(w.pos, () => spacerDom(w), {
      side: -1,
      key: `ps-${keyOf(w)}`,
      ignoreSelection: true,
    }),
  )
  view.dispatch(view.state.tr.setMeta(pageKey, { decos: DecorationSet.create(view.state.doc, decos), sig }).setMeta('addToHistory', false))
  return true
}

/** The blocks inside a node that are laid out one under another: list items are opened up. */
function blockPieces(view: EditorView, parent: PMNode, parentPos: number) {
  const out: { pos: number; end: number; el: HTMLElement; text: boolean; brk: boolean }[] = []
  const add = (node: PMNode, pos: number) => {
    const name = node.type.name
    if (OPENED.has(name)) {
      node.forEach((child, o) => add(child, pos + 1 + o))
      return
    }
    const el = view.nodeDOM(pos) as HTMLElement | null
    if (el instanceof HTMLElement) out.push({ pos, end: pos + node.nodeSize, el, text: node.isTextblock, brk: name === 'pageBreak' })
  }
  parent.forEach((child, o) => add(child, parentPos + 1 + o))
  return out
}

function spacerDom(w: Spacer): HTMLElement {
  const gap = document.createElement('div')
  gap.className = 'page-gap'
  gap.style.bottom = `${w.mt + (w.rh ?? 0)}px`
  gap.style.height = `${PAGE_GAP}px`
  let el: HTMLElement
  if (w.kind === 'row') {
    el = document.createElement('tr')
    const td = document.createElement('td')
    td.colSpan = Math.max(1, w.cols)
    td.appendChild(gap)
    el.appendChild(td)
    if (w.rep) td.appendChild(repeatDom(w.rep))
  } else {
    el = document.createElement(w.kind === 'line' ? 'span' : 'div')
    el.appendChild(gap)
  }
  if (w.rep && w.kind !== 'row') el.appendChild(repeatDom(w.rep))
  if (w.cell) {
    // The cell's borders would run on through the bottom and top margins: cover them.
    // Printed, the cut is a block filling the rest of the sheet, then a page break.
    const part = (cls: string) => el.appendChild(document.createElement('div')).classList.add(cls)
    part('cell-cover')
    part('cell-pre')
    part('cell-post')
    el.appendChild(gap)
    el.style.setProperty('--mb', `${w.mb}px`)
    el.style.setProperty('--pre', `${Math.max(0, w.h - PAGE_GAP - w.mt - CELL_PRINT_SLACK)}px`)
  }
  el.className = `page-spacer ${w.kind}${w.cell ? ' cell' : ''}`
  el.contentEditable = 'false'
  el.dataset.at = `${w.kind}${w.pos}`
  el.style.height = `${w.h}px`
  el.style.setProperty('--indent', `${w.indent}px`)
  el.style.setProperty('--top', `${w.mt}px`)
  el.style.setProperty('--rep', `${w.rh ?? 0}px`)
  el.style.setProperty('--sw', `${w.sw}px`)
  if (w.page) el.style.setProperty('page', w.page)
  return el
}

const allHeader = (row: PMNode) => {
  let all = true
  row.forEach((c) => (all &&= c.type.name === 'tableHeader'))
  return all
}

/** A copy of a table's header rows, to draw at the top of the pages it goes on to. */
function headerClone(table: HTMLElement, rows: { el: HTMLElement }[], h: number, width: number, zoom: number): Repeat {
  const t = table.cloneNode(false) as HTMLElement
  const cg = table.querySelector(':scope > colgroup')
  if (cg) t.appendChild(cg.cloneNode(true))
  const body = t.appendChild(document.createElement('tbody'))
  for (const r of rows) {
    const tr = body.appendChild(r.el.cloneNode(true)) as HTMLTableRowElement
    // Each cell at its measured width, or a word could wrap differently in the copy.
    Array.from((r.el as HTMLTableRowElement).cells).forEach((c, i) => {
      const w = `${c.getBoundingClientRect().width / zoom}px`
      const cc = tr.cells[i]
      if (cc) (cc.style.width = w), (cc.style.minWidth = w), (cc.style.maxWidth = w)
    })
  }
  for (const e of t.querySelectorAll('.page-spacer')) e.remove()
  // A note reference in the copy shows its original's number and doesn't count as
  // another note (the numbers come from a CSS counter that every reference advances).
  const root = table.closest('.ProseMirror')
  if (root) {
    const copies = t.querySelectorAll<HTMLElement>('.note-ref[data-note]')
    const originals = rows.flatMap((r) => Array.from(r.el.querySelectorAll<HTMLElement>('.note-ref[data-note]')))
    originals.forEach((o, k) => {
      const kind = o.dataset.note === 'endnote' ? 'endnote' : 'footnote'
      const all = Array.from(root.querySelectorAll<HTMLElement>(`.note-ref[data-note="${kind}"]`)).filter((e) => !e.closest('.repeat-head'))
      const n = all.indexOf(o) + 1
      if (copies[k] && n > 0) copies[k].dataset.n = kind === 'endnote' ? formatPageNumber(n, 'lowerRoman') : String(n)
    })
  }
  for (const e of t.querySelectorAll('.selectedCell, .ProseMirror-selectednode')) e.classList.remove('selectedCell', 'ProseMirror-selectednode')
  for (const e of t.querySelectorAll('[contenteditable]')) e.removeAttribute('contenteditable')
  t.classList.add('repeat-head')
  t.style.width = `${width}px`
  const html = t.outerHTML
  return { html, h, left: 0, hash: hashOf(html) }
}

function repeatDom(rep: Repeat): HTMLElement {
  const tpl = document.createElement('template')
  tpl.innerHTML = rep.html
  const t = tpl.content.firstElementChild as HTMLElement
  t.style.left = `${rep.left}px`
  t.setAttribute('aria-hidden', 'true')
  return t
}

type Line = { pos: number; top: number; bottom: number }

const atNatural = (view: EditorView, natural: (y: number) => number) => (p: number) => {
  // A floating picture is drawn away from its line: measure the text after it.
  const doc = view.state.doc
  for (let n = doc.nodeAt(p); n && n.type.name === 'image' && n.attrs.wrap && p < doc.content.size; n = doc.nodeAt(p)) p++
  const c = view.coordsAtPos(p, 1)
  return { top: natural(c.top), bottom: natural(c.bottom) }
}

/** The lines of a textblock: where each starts, and its top and bottom (in whatever measure `at` gives, growing down the text). */
function lineStarts(view: EditorView, from: number, end: number, at: (p: number) => { top: number; bottom: number }): Line[] {
  const start = from + 1
  const stop = end - 1
  if (stop <= start) return []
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
