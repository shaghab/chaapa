// Word features beyond plain formatting: page fields, footnotes and endnotes,
// comments, tracked changes, text boxes, wrapped pictures and line metrics.
import { Extension, Mark, Node, getMarkRange, mergeAttributes } from '@tiptap/core'
import Document from '@tiptap/extension-document'
import Image from '@tiptap/extension-image'
import { Plugin, PluginKey, TextSelection, type EditorState, type Transaction } from '@tiptap/pm/state'
import { ReplaceStep } from '@tiptap/pm/transform'
import { DOMSerializer, Fragment, type Node as PMNode, type Schema, type Mark as PMMark } from '@tiptap/pm/model'
import { Decoration, DecorationSet } from '@tiptap/pm/view'

export interface Comment {
  author: string
  text: string
  initials?: string
  date?: string
}

/** The document node carries headers, footers and comment texts as attributes. */
export const WordDocument = Document.extend({
  // Section breaks and columns sit only at the top level.
  content: '(block | section)+',
  addAttributes() {
    return {
      headers: { default: null },
      footers: { default: null },
      titlePage: { default: false },
      // The last section's page numbering (SectionHF); earlier sections keep theirs on their breaks.
      pageStart: { default: null },
      pageFormat: { default: null },
      evenOdd: { default: false },
      comments: { default: null },
    }
  },
})

// ------------------------------------------------------------------ fields

/** Fills in a field's text (PAGE / NUMPAGES) for where its element sits. */
export const fields = { resolve: (_kind: string, _el: HTMLElement): string => '1' }

export function refreshFields(root: ParentNode = document) {
  root.querySelectorAll<HTMLElement>('[data-field]').forEach((el) => {
    const t = fields.resolve(el.dataset.field!, el)
    if (el.textContent !== t) el.textContent = t
  })
}

export const Field = Node.create({
  name: 'field',
  group: 'inline',
  inline: true,
  atom: true,
  selectable: true,
  addAttributes: () => ({
    kind: { default: 'page', parseHTML: (el) => el.getAttribute('data-field'), renderHTML: (a) => ({ 'data-field': a.kind }) },
  }),
  parseHTML: () => [{ tag: 'span[data-field]' }],
  renderHTML: ({ HTMLAttributes }) => ['span', mergeAttributes(HTMLAttributes, { class: 'field' }), '1'],
  addNodeView:
    () =>
    ({ node }) => {
      const dom = document.createElement('span')
      dom.className = 'field'
      dom.dataset.field = node.attrs.kind
      dom.textContent = '1'
      requestAnimationFrame(() => dom.isConnected && refreshFields(dom.parentElement ?? dom))
      return { dom, ignoreMutation: () => true }
    },
})

// ------------------------------------------------------------------ notes

export const Footnote = Node.create({
  name: 'footnote',
  group: 'inline',
  inline: true,
  atom: true,
  selectable: true,
  addAttributes: () => ({
    kind: { default: 'footnote', parseHTML: (el) => el.getAttribute('data-note'), renderHTML: (a) => ({ 'data-note': a.kind }) },
    content: {
      default: [],
      parseHTML: (el) => {
        try {
          return JSON.parse(el.getAttribute('data-content') || '[]')
        } catch {
          return []
        }
      },
      renderHTML: (a) => ({ 'data-content': JSON.stringify(a.content ?? []) }),
    },
    // A Markdown file's own name for the note ([^label]).
    label: { default: null, parseHTML: (el) => el.getAttribute('data-label'), renderHTML: (a) => (a.label ? { 'data-label': a.label } : {}) },
  }),
  parseHTML: () => [{ tag: 'sup[data-note]' }],
  renderHTML: ({ HTMLAttributes }) => ['sup', mergeAttributes(HTMLAttributes, { class: 'note-ref' })],
})

/** Footnotes or endnotes in document order, numbered from 1. */
export function collectNotes(doc: PMNode, kind: 'footnote' | 'endnote') {
  const out: { pos: number; node: PMNode; n: number }[] = []
  doc.descendants((node, pos) => {
    if (node.type.name === 'footnote' && node.attrs.kind === kind) out.push({ pos, node, n: out.length + 1 })
  })
  return out
}

export const roman = (n: number) => {
  const t: [number, string][] = [[1000, 'm'], [900, 'cm'], [500, 'd'], [400, 'cd'], [100, 'c'], [90, 'xc'], [50, 'l'], [40, 'xl'], [10, 'x'], [9, 'ix'], [5, 'v'], [4, 'iv'], [1, 'i']]
  let s = ''
  for (const [v, r] of t) while (n >= v) (s += r), (n -= v)
  return s
}

/** Renders stored block JSON (a header, a note) as static HTML. */
export function renderBlocks(schema: Schema, blocks: unknown[] | undefined): globalThis.Node {
  try {
    const doc = schema.nodeFromJSON({ type: 'doc', content: blocks?.length ? blocks : [{ type: 'paragraph' }] })
    return DOMSerializer.fromSchema(schema).serializeFragment(doc.content)
  } catch {
    return document.createDocumentFragment()
  }
}

const endnotesKey = new PluginKey('endnotes')

/** Shows the endnotes after the last page's text, as Word does. */
export const Endnotes = Extension.create({
  name: 'endnotes',
  addProseMirrorPlugins() {
    return [
      new Plugin({
        key: endnotesKey,
        props: {
          decorations(state) {
            const notes = collectNotes(state.doc, 'endnote')
            if (!notes.length) return null
            const sig = JSON.stringify(notes.map((n) => n.node.attrs.content))
            const widget = Decoration.widget(
              state.doc.content.size,
              () => {
                const el = document.createElement('div')
                el.className = 'endnotes'
                el.contentEditable = 'false'
                for (const n of notes) {
                  const item = document.createElement('div')
                  item.className = 'note'
                  item.dataset.index = String(n.n - 1)
                  item.dataset.kind = 'endnote'
                  const num = document.createElement('span')
                  num.className = 'note-num'
                  num.textContent = roman(n.n)
                  const body = document.createElement('div')
                  body.className = 'note-body'
                  body.appendChild(renderBlocks(state.schema, n.node.attrs.content))
                  item.append(num, body)
                  el.appendChild(item)
                }
                return el
              },
              { side: 1, key: `endnotes-${hash(sig)}`, ignoreSelection: true, stopEvent: () => true },
            )
            return DecorationSet.create(state.doc, [widget])
          },
        },
      }),
    ]
  },
})

function hash(s: string) {
  let h = 0
  for (let i = 0; i < s.length; i++) h = (Math.imul(31, h) + s.charCodeAt(i)) | 0
  return (h >>> 0).toString(36) + s.length
}

// ------------------------------------------------------------------ comments

export const CommentMark = Mark.create({
  name: 'comment',
  inclusive: false,
  // Comments may overlap.
  excludes: '',
  addAttributes: () => ({
    id: { default: null, parseHTML: (el) => el.getAttribute('data-comment'), renderHTML: (a) => ({ 'data-comment': a.id }) },
  }),
  parseHTML: () => [{ tag: 'span[data-comment]' }],
  renderHTML: ({ HTMLAttributes }) => ['span', mergeAttributes(HTMLAttributes, { class: 'comment-mark' }), 0],
})

/** Where each comment's marked text starts and ends. */
export function commentRanges(doc: PMNode) {
  const out = new Map<string, { from: number; to: number }>()
  doc.descendants((node, pos) => {
    for (const m of node.marks) {
      if (m.type.name !== 'comment') continue
      const r = out.get(m.attrs.id)
      if (r) r.to = pos + node.nodeSize
      else out.set(m.attrs.id, { from: pos, to: pos + node.nodeSize })
    }
  })
  return out
}

// ------------------------------------------------------------------ tracked changes

const changeAttrs = () => ({
  author: { default: '', parseHTML: (el: HTMLElement) => el.getAttribute('data-author') || '', renderHTML: (a: any) => ({ 'data-author': a.author, title: `${a.author || 'Unknown'}${a.date ? ' · ' + new Date(a.date).toLocaleString() : ''}` }) },
  date: { default: null, parseHTML: (el: HTMLElement) => el.getAttribute('data-date'), renderHTML: (a: any) => (a.date ? { 'data-date': a.date } : {}) },
})

export const Insertion = Mark.create({
  name: 'insertion',
  inclusive: false,
  // Text can be inserted by one reviewer and deleted by another, as in Word.
  excludes: 'insertion',
  addAttributes: changeAttrs,
  parseHTML: () => [{ tag: 'ins' }],
  renderHTML: ({ HTMLAttributes }) => ['ins', mergeAttributes(HTMLAttributes, { class: 'change-ins' }), 0],
})

export const Deletion = Mark.create({
  name: 'deletion',
  inclusive: false,
  excludes: 'deletion',
  addAttributes: changeAttrs,
  parseHTML: () => [{ tag: 'del' }],
  renderHTML: ({ HTMLAttributes }) => ['del', mergeAttributes(HTMLAttributes, { class: 'change-del' }), 0],
})

export const review = { tracking: false, author: 'Author' }
export const SKIP_TRACKING = 'chaapaSkipTracking'

/**
 * Track Changes: while on, typed text is marked as an insertion and deleted
 * text stays in place, marked as a deletion. Deleting your own tracked
 * insertion removes it for good; another author's is marked as deleted.
 */
export const TrackChanges = Extension.create({
  name: 'trackChanges',
  addProseMirrorPlugins() {
    return [
      new Plugin({
        key: new PluginKey('trackChanges'),
        appendTransaction(trs, oldState, newState) {
          if (!review.tracking || trs.length !== 1) return null
          const t = trs[0]
          if (!t.docChanged || t.getMeta(SKIP_TRACKING) || t.getMeta('history$') || t.getMeta('preventUpdate')) return null
          return track(t, oldState, newState)
        },
      }),
    ]
  },
})

function track(t: Transaction, oldState: EditorState, newState: EditorState): Transaction | null {
  const schema = newState.schema
  const ins = schema.marks.insertion
  const del = schema.marks.deletion
  const date = new Date().toISOString().replace(/\.\d+Z$/, 'Z')
  const attrs = { author: review.author, date }
  const tr = newState.tr
  let caret: number | null = null
  for (let i = 0; i < t.steps.length; i++) {
    const step = t.steps[i]
    if (!(step instanceof ReplaceStep)) continue
    const { from, to, slice } = step as unknown as { from: number; to: number; slice: any }
    const rest = t.mapping.slice(i + 1)
    if (slice.size) {
      const a = tr.mapping.map(rest.map(from, 1), 1)
      const b = tr.mapping.map(rest.map(from + slice.size, -1), -1)
      if (b > a) {
        tr.removeMark(a, b, del)
        tr.addMark(a, b, ins.create(attrs))
      }
    }
    if (to <= from) continue
    // Put deleted text back, marked as deleted (unless it was this author's tracked insertion).
    const removed = t.docs[i].slice(from, to)
    const at = tr.mapping.map(rest.map(from, -1), -1)
    const before = tr.doc.content.size
    tr.replace(at, at, removed)
    const end = at + (tr.doc.content.size - before)
    const drop: [number, number][] = []
    tr.doc.nodesBetween(at, end, (node, pos) => {
      if (!node.isInline) return true
      const s = Math.max(pos, at)
      const e = Math.min(pos + node.nodeSize, end)
      if (node.marks.some((m) => m.type === ins && m.attrs.author === review.author)) drop.push([s, e])
      else if (!node.marks.some((m) => m.type === del)) tr.addMark(s, e, del.create(attrs))
      return false
    })
    let kept = end - at
    for (const [s, e] of drop.reverse()) {
      tr.delete(s, e)
      kept -= e - s
    }
    const sel = oldState.selection
    if (sel.empty) caret = sel.from === to ? at : at + kept // Backspace : Delete
  }
  if (!tr.docChanged) return null
  if (caret !== null) tr.setSelection(TextSelection.near(tr.doc.resolve(Math.min(caret, tr.doc.content.size))))
  return tr.setMeta(SKIP_TRACKING, true)
}

type Change = { from: number; to: number; mark: PMMark }

/** Tracked changes, with neighbouring pieces of one change merged. */
export function collectChanges(doc: PMNode, from = 0, to = doc.content.size): Change[] {
  const out: Change[] = []
  // The latest piece of each kind, so an insertion and a deletion on the same text merge separately.
  const last = new Map<string, Change>()
  doc.nodesBetween(from, to, (node, pos) => {
    if (!node.isInline) return true
    const s = Math.max(pos, from)
    const e = Math.min(pos + node.nodeSize, to)
    for (const mark of node.marks) {
      const kind = mark.type.name
      if (kind !== 'insertion' && kind !== 'deletion') continue
      const prev = last.get(kind)
      if (prev && prev.to === s && prev.mark.eq(mark)) prev.to = e
      else {
        const c = { from: s, to: e, mark }
        out.push(c)
        last.set(kind, c)
      }
    }
    return false
  })
  return out.sort((a, b) => a.from - b.from || a.to - b.to)
}

/** Accepts or rejects the changes in a range, or the change at the caret. */
export function resolveChanges(state: EditorState, accept: boolean, all: boolean): Transaction | null {
  const { from, to, empty, $from } = state.selection
  let changes: Change[]
  if (all) changes = collectChanges(state.doc)
  else if (!empty) changes = collectChanges(state.doc, from, to)
  else {
    const marks = [...($from.nodeAfter?.marks ?? []), ...($from.nodeBefore?.marks ?? [])].filter((m) => m.type.name === 'insertion' || m.type.name === 'deletion')
    // The most recent change first: a deletion made over someone's insertion.
    const mark = marks.find((m) => m.type.name === 'deletion') ?? marks[0]
    const range = mark && getMarkRange($from, mark.type, mark.attrs)
    if (!range || !mark) return null
    changes = [{ from: range.from, to: range.to, mark }]
  }
  if (!changes.length) return null
  const tr = state.tr
  // Changes can overlap (an insertion that was then deleted), so map each through the edits so far.
  for (const c of changes) {
    const a = tr.mapping.map(c.from, 1)
    const b = tr.mapping.map(c.to, -1)
    if (b <= a) continue
    const remove = (c.mark.type.name === 'insertion') !== accept
    if (remove) tr.delete(a, b)
    else tr.removeMark(a, b, c.mark.type)
  }
  return tr.setMeta(SKIP_TRACKING, true)
}

// ------------------------------------------------------------------ text boxes

/**
 * Where a floating picture or text box sits, as Word keeps it: how text wraps
 * (null: in line), a side, and on each axis an offset in px (or an alignment)
 * from the page, its margins, the column or the paragraph.
 */
export const FLOAT_ATTRS = ['wrap', 'align', 'posX', 'posY', 'relX', 'relY', 'alignX', 'alignY'] as const
const dataName = (k: string) => `data-${k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`
const floatAttrs = () =>
  Object.fromEntries(
    FLOAT_ATTRS.map((k) => [
      k,
      {
        default: null,
        parseHTML: (el: HTMLElement) => {
          const v = el.getAttribute(dataName(k))
          if (v === null || v === '') return null
          return k === 'posX' || k === 'posY' ? (Number.isFinite(Number(v)) ? Number(v) : null) : v
        },
        renderHTML: (a: Record<string, unknown>) => (a[k] == null ? {} : { [dataName(k)]: String(a[k]) }),
      },
    ]),
  )

export const TextBox = Node.create({
  name: 'textBox',
  group: 'block',
  content: 'block+',
  isolating: true,
  defining: true,
  addAttributes: () => ({
    width: {
      default: null,
      parseHTML: (el) => Number(el.getAttribute('data-width')) || null,
      renderHTML: (a) => (a.width ? { 'data-width': a.width, style: `width:${a.width}px` } : {}),
    },
    ...floatAttrs(),
  }),
  parseHTML: () => [{ tag: 'div[data-text-box]' }],
  // An outer block holds the box: in the text flow even when the box itself is
  // placed on the page, so the box moves with the text around it.
  renderHTML: ({ HTMLAttributes }) => [
    'div',
    { class: 'text-box-anchor' },
    ['div', mergeAttributes(HTMLAttributes, { 'data-text-box': '', class: 'text-box' }), 0],
  ],
})

// ------------------------------------------------------------------ pictures

/** Pictures can float with text wrapped around them, and keep Word-only formats. */
export const WordImage = Image.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      ...floatAttrs(),
      // Original EMF/WMF bytes (base64), saved back unchanged.
      original: { default: null, renderHTML: () => ({}), parseHTML: () => null },
      originalType: { default: null, renderHTML: () => ({}), parseHTML: () => null },
      // A Markdown file's own path (or address) for the picture, written back as it was.
      file: { default: null, renderHTML: () => ({}), parseHTML: () => null },
    }
  },
  addProseMirrorPlugins() {
    // Floating objects are found by this key (editor id + position) to be placed on the page.
    const id = `f${++floatEditors}-`
    return [
      ...(this.parent?.() ?? []),
      new Plugin({
        props: {
          decorations: (state) => {
            const decos: Decoration[] = []
            state.doc.descendants((node, pos, parent) => {
              const name = node.type.name
              if ((name === 'image' || name === 'textBox') && node.attrs.wrap) {
                const abs = node.attrs.wrap === 'behind' || node.attrs.wrap === 'front'
                decos.push(
                  Decoration.node(pos, pos + node.nodeSize, {
                    class: `wrap wrap-${node.attrs.wrap} align-${node.attrs.align || 'left'}${abs ? ' fl-abs' : ''}`,
                    'data-fl': `${id}${pos}`,
                  }),
                )
                // A picture placed on the page is measured from its paragraph.
                if (abs && name === 'image' && parent?.isTextblock) {
                  const at = state.doc.resolve(pos)
                  decos.push(Decoration.node(at.before(), at.after(), { class: 'fl-anchor' }))
                }
              }
              return node.isBlock
            })
            return decos.length ? DecorationSet.create(state.doc, decos) : null
          },
        },
      }),
    ]
  },
})
let floatEditors = 0

// ------------------------------------------------------------------ line metrics

/** Word's single line height for a font, as a multiple of its size. */
const factors = new Map<string, number>()
export function lineFactor(font: string): number {
  const key = font.split(',')[0].replace(/["']/g, '').trim()
  let f = factors.get(key)
  if (f) return f
  const ctx = document.createElement('canvas').getContext('2d')!
  ctx.font = `100px "${key}", Calibri, Carlito, sans-serif`
  const m = ctx.measureText('Hg')
  f = Math.min(1.6, Math.max(1, (m.fontBoundingBoxAscent + m.fontBoundingBoxDescent) / 100 || 1.22))
  factors.set(key, f)
  return f
}
export const clearLineFactors = () => factors.clear()

/** Gives paragraphs set in another font that font's line height. */
export const LineMetrics = Extension.create({
  name: 'lineMetrics',
  addProseMirrorPlugins() {
    return [
      new Plugin({
        props: {
          decorations: (state) => {
            const decos: Decoration[] = []
            state.doc.descendants((node, pos) => {
              if (!node.isTextblock) return true
              let font: string | null = null
              node.forEach((c) => {
                if (font === null && c.isText) font = c.marks.find((m) => m.type.name === 'textStyle')?.attrs.fontFamily ?? ''
              })
              if (font) decos.push(Decoration.node(pos, pos + node.nodeSize, { style: `--lf:${lineFactor(font)}` }))
              return false
            })
            return decos.length ? DecorationSet.create(state.doc, decos) : null
          },
        },
      }),
    ]
  },
})

// ------------------------------------------------------------------ raw HTML (from Markdown)

/** An HTML block of a Markdown file: shown as its source and saved back unchanged. */
export const HtmlBlock = Node.create({
  name: 'htmlBlock',
  group: 'block',
  atom: true,
  selectable: true,
  addAttributes() {
    return { html: { default: '' } }
  },
  parseHTML() {
    return [{ tag: 'div[data-html-block]', getAttrs: (el) => ({ html: (el as HTMLElement).textContent ?? '' }) }]
  },
  renderHTML({ node }) {
    return ['div', { 'data-html-block': '', class: 'html-block', title: 'HTML' }, node.attrs.html]
  },
})

/** HTML inside a Markdown paragraph that has no other form here: kept as it was typed. */
export const RawHtml = Mark.create({
  name: 'rawHtml',
  excludes: '_',
  code: true,
  parseHTML() {
    return [{ tag: 'span[data-raw-html]' }]
  },
  renderHTML() {
    return ['span', { 'data-raw-html': '', class: 'raw-html' }, 0]
  },
})
