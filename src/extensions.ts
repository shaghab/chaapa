import { Extension, Node, mergeAttributes } from '@tiptap/core'
import { Plugin, PluginKey, EditorState } from '@tiptap/pm/state'
import { Decoration, DecorationSet, EditorView } from '@tiptap/pm/view'
import { TableCell } from '@tiptap/extension-table'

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
/** Word's "single" spacing is a little taller than the font size. */
export const cssLineHeight = (v: string) => (v.endsWith('pt') ? v : String(+(parseFloat(v) * 1.15).toFixed(3)))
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
            renderHTML: (a) => (a.lineHeight ? { 'data-line-height': a.lineHeight, style: `line-height:${cssLineHeight(String(a.lineHeight))}` } : {}),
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

export const PAGE_GAP = 28
const pageKey = new PluginKey<{ decos: DecorationSet; sig: string }>('pagination')

export interface PageInfo {
  pages: number
}

/**
 * Lays the document out as separate pages, like Word's Print Layout.
 * Measures each block and inserts a spacer before the first block that would
 * run past the bottom margin. A block taller than a page is not split.
 */
export function createPagination(getGeometry: () => PageGeometry, getZoom: () => number, onLayout: (info: PageInfo) => void) {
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
              return { decos: value.decos.map(tr.mapping, tr.doc), sig: value.sig }
            },
          },
          props: {
            decorations: (state) => pageKey.getState(state)?.decos,
          },
          view(view) {
            let raf = 0
            const schedule = () => {
              cancelAnimationFrame(raf)
              raf = requestAnimationFrame(() => layout(view, getGeometry(), getZoom(), onLayout))
            }
            const onLoad = (e: Event) => {
              if ((e.target as HTMLElement).tagName === 'IMG') schedule()
            }
            view.dom.addEventListener('load', onLoad, true)
            window.addEventListener('chaapa:relayout', schedule)
            schedule()
            return {
              update: schedule,
              destroy() {
                cancelAnimationFrame(raf)
                view.dom.removeEventListener('load', onLoad, true)
                window.removeEventListener('chaapa:relayout', schedule)
              },
            }
          },
        }),
      ]
    },
  })
}

function layout(view: EditorView, g: PageGeometry, zoom: number, onLayout: (info: PageInfo) => void) {
  if (!view.dom.isConnected) return
  const contentH = g.height - g.marginTop - g.marginBottom
  const origin = view.dom.getBoundingClientRect().top
  const spacers = Array.from(view.dom.querySelectorAll<HTMLElement>(':scope .page-spacer')).map((el) => {
    const r = el.getBoundingClientRect()
    return { top: (r.top - origin) / zoom, h: r.height / zoom }
  })
  // Position with the current spacers taken out.
  const natural = (y: number) => {
    let shift = 0
    for (const s of spacers) if (s.top < y - 0.5) shift += s.h
    return y - shift
  }

  type Unit = { pos: number; end: number; el: HTMLElement; isBreak: boolean }
  const units: Unit[] = []
  view.state.doc.forEach((node, offset) => {
    if (node.type.name === 'bulletList' || node.type.name === 'orderedList') {
      node.forEach((li, liOffset) => {
        const pos = offset + 1 + liOffset
        const el = view.nodeDOM(pos) as HTMLElement | null
        if (el instanceof HTMLElement) units.push({ pos, end: pos + li.nodeSize, el, isBreak: false })
      })
    } else {
      const el = view.nodeDOM(offset) as HTMLElement | null
      if (el instanceof HTMLElement) units.push({ pos: offset, end: offset + node.nodeSize, el, isBreak: node.type.name === 'pageBreak' })
    }
  })

  const fill = (used: number) => Math.max(0, Math.round(contentH - used)) + g.marginBottom + PAGE_GAP + g.marginTop
  const wanted: { pos: number; h: number }[] = []
  let pageStart = 0
  let pages = 1
  for (const u of units) {
    const r = u.el.getBoundingClientRect()
    const top = natural((r.top - origin) / zoom)
    const bottom = top + r.height / zoom
    if (u.isBreak) {
      wanted.push({ pos: u.end, h: fill(bottom - pageStart) })
      pageStart = bottom
      pages++
      continue
    }
    if (bottom - pageStart > contentH + 0.5 && top > pageStart + 0.5) {
      wanted.push({ pos: u.pos, h: fill(top - pageStart) })
      pageStart = top
      pages++
    }
    while (bottom - pageStart > contentH + 0.5) {
      pageStart += contentH // block taller than a page overflows onto the next
      pages++
    }
  }

  const sig = wanted.map((w) => `${w.pos}:${w.h}`).join(',')
  onLayout({ pages })
  if (sig === pageKey.getState(view.state)?.sig) return
  const decos = wanted.map((w) =>
    Decoration.widget(
      w.pos,
      () => {
        const el = document.createElement('div')
        el.className = 'page-spacer'
        el.contentEditable = 'false'
        el.style.height = `${w.h}px`
        const gap = document.createElement('div')
        gap.className = 'page-gap'
        gap.style.bottom = `${g.marginTop}px`
        gap.style.height = `${PAGE_GAP}px`
        el.appendChild(gap)
        return el
      },
      { side: -1, key: `ps-${w.pos}-${w.h}`, ignoreSelection: true },
    ),
  )
  view.dispatch(view.state.tr.setMeta(pageKey, { decos: DecorationSet.create(view.state.doc, decos), sig }).setMeta('addToHistory', false))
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
