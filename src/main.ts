import { TaskList, TaskItem } from '@tiptap/extension-list'
import './style.css'
import { Editor } from '@tiptap/core'
import { EditorState, Selection, TextSelection } from '@tiptap/pm/state'
import type { AnyExtension } from '@tiptap/core'
import StarterKit from '@tiptap/starter-kit'
import { TextStyle, Color, FontFamily, FontSize } from '@tiptap/extension-text-style'
import Highlight from '@tiptap/extension-highlight'
import TextAlign from '@tiptap/extension-text-align'
import Subscript from '@tiptap/extension-subscript'
import Superscript from '@tiptap/extension-superscript'
import { Table, TableHeader } from '@tiptap/extension-table'
import { Fragment, NodeRange, Slice, type Node as PMNode } from '@tiptap/pm/model'
import { createIcons, icons } from './icons'
import * as api from './api'
import type { PageSetup } from './api'
import {
  ParagraphFormat, PageBreak, SectionBreak, Columns, ShadedTableCell, WordTableRow, Search, searchKey, createPagination, sectionsOf, sectionLook, pageName, sectionHF, setSectionHF, HF_DEFAULTS,
  type SearchState, type PageProps, type SectionStart,
} from './extensions'
import {
  WordDocument, Field, Footnote, HtmlBlock, RawHtml, CommentMark, Insertion, Deletion, TrackChanges, TextBox, WordImage, Endnotes, LineMetrics,
  review, resolveChanges, collectChanges, lineFactor, clearLineFactors, refreshFields,
} from './features'
import { setupFloats } from './floats'
import { setupChrome, initials, type SubKind } from './chrome'

// ================================================================ state

const DEFAULT_PAGE: PageSetup = { width: 8.5, height: 11, marginTop: 1, marginRight: 1, marginBottom: 1, marginLeft: 1 }
const DEFAULT_FONT = 'Calibri'
const HEADING_SIZES: Record<number, number> = { 1: 16, 2: 13, 3: 12, 4: 11, 5: 11, 6: 11 }
const FONT_SIZES = [8, 9, 10, 10.5, 11, 12, 14, 16, 18, 20, 22, 24, 26, 28, 36, 48, 72]
const FONTS = [
  'Calibri', 'Calibri Light', 'Aptos', 'Arial', 'Arial Black', 'Book Antiqua', 'Cambria', 'Candara', 'Century Gothic',
  'Comic Sans MS', 'Consolas', 'Constantia', 'Corbel', 'Courier New', 'Franklin Gothic Medium', 'Garamond', 'Georgia',
  'Impact', 'Lucida Console', 'Palatino Linotype', 'Segoe UI', 'Tahoma', 'Times New Roman', 'Trebuchet MS', 'Verdana',
]

const app = {
  path: null as string | null,
  name: 'Document1',
  dirty: false,
  /** Bumped on every edit; lets a save tell whether newer edits arrived meanwhile. */
  revision: 0,
  page: { ...DEFAULT_PAGE },
  zoom: 100,
  pages: 1,
  /** Pageless view (Word's Web Layout): one continuous sheet. */
  pageless: false,
  /** The file's format: a Markdown file can't keep fonts, colours, page layout... */
  format: 'docx' as api.Format,
  /** A Markdown file as read (or last saved), handed back on saving. */
  md: null as any,
  fontColor: '#ff0000',
  highlight: '#ffff00',
}

const $ = <T extends HTMLElement = HTMLElement>(sel: string) => document.querySelector(sel) as T
const $$ = <T extends HTMLElement = HTMLElement>(sel: string) => Array.from(document.querySelectorAll(sel)) as T[]
const px = (inches: number) => inches * 96
const paper = $('#paper')
const workspace = $('#workspace')
const zoomBox = $('#zoom-box')

// ================================================================ editor

/** Everything that can be in a document's text: shared by the body and by header, footer and note editors. */
const contentExtensions = (): AnyExtension[] => [
  StarterKit.configure({
    document: false,
    heading: { levels: [1, 2, 3, 4, 5, 6] },
    link: { openOnClick: false, autolink: true, defaultProtocol: 'https' },
  }),
  WordDocument,
  TextStyle,
  Color,
  FontFamily,
  FontSize,
  Highlight.configure({ multicolor: true }),
  TextAlign.configure({ types: ['heading', 'paragraph'], alignments: ['left', 'center', 'right', 'justify'] }),
  Subscript,
  Superscript,
  TaskList,
  TaskItem.configure({ nested: true }),
  HtmlBlock,
  RawHtml,
  WordImage.configure({
    inline: true,
    allowBase64: true,
    resize: { enabled: true, directions: ['top-left', 'top-right', 'bottom-left', 'bottom-right'], minWidth: 16, minHeight: 16, alwaysPreserveAspectRatio: true },
  }),
  Table.configure({ resizable: true, cellMinWidth: 24 }),
  WordTableRow,
  TableHeader,
  ShadedTableCell,
  ParagraphFormat,
  PageBreak,
  SectionBreak,
  Columns,
  Field,
  Footnote,
  CommentMark,
  Insertion,
  Deletion,
  TextBox,
  LineMetrics,
]

const pagination = createPagination(
  () => app.page,
  () => zoomScale(),
  () => chrome?.measureNotes() ?? [],
  (info) => {
    app.pages = info.pages
    paper.style.setProperty('--pages', String(info.pages))
    paper.style.setProperty('--sheets-h', `${info.geoms.reduce((a, g) => a + g.height, 0)}px`)
    chrome?.render(info)
    placeFloats()
    window.dispatchEvent(new Event('chaapa:layouted'))
    scheduleUI()
  },
  () => app.pageless,
)
/** The paper is as wide as the widest page. */
let paperW = px(DEFAULT_PAGE.width)
const zoomScale = () => paper.getBoundingClientRect().width / paperW || 1

const editor = new Editor({
  element: $('#editor'),
  extensions: [...contentExtensions(), Search, TrackChanges, Endnotes, pagination],
  content: '<p></p>',
  autofocus: 'start',
  editorProps: {
    attributes: { spellcheck: 'true', 'aria-label': 'Document' },
    handlePaste: (_view, event) => insertImageFiles(event.clipboardData?.files),
    transformPasted: (slice) => (app.format === 'md' ? markdownSlice(slice) : slice),
    handleDrop: (_view, event) => insertImageFiles((event as DragEvent).dataTransfer?.files),
    handleClick: (_view, _pos, event) => {
      const a = (event.target as HTMLElement).closest('a')
      if (a && (event.ctrlKey || event.metaKey)) {
        void api.openUrl(a.getAttribute('href') || '')
        return true
      }
      return false
    },
    handleDoubleClickOn: (_view, pos, node) => {
      if (node.type.name !== 'footnote') return false
      const kind = node.attrs.kind as 'footnote' | 'endnote'
      let index = -1
      editor.state.doc.descendants((n, p) => {
        if (n.type.name === 'footnote' && n.attrs.kind === kind && p <= pos) index++
      })
      chrome.editNote(kind, Math.max(0, index))
      return true
    },
  },
  onUpdate: () => {
    markDirty()
    applySections()
  },
  onTransaction: () => scheduleUI(),
})

/** The editor the ribbon acts on: the body, or an open header, footer or note. */
let subEditor: Editor | null = null
let subKind: SubKind | null = null
const ed = () => subEditor ?? editor

const me = { name: 'Author', initials: 'A' }
// Floating pictures and text boxes: placed after each layout and change. Wrapped
// ones moved by their offsets change where text goes, so the pages are laid out again.
let floats: ReturnType<typeof setupFloats> | null = null
let floatFrame = 0
function placeFloats() {
  if (floats?.place()) window.dispatchEvent(new Event('chaapa:relayout'))
}
/** Places them on the next frame: after a change in the document or an open header, footer or note. */
function schedulePlace() {
  if (!floatFrame) floatFrame = requestAnimationFrame(() => ((floatFrame = 0), placeFloats()))
}
const chrome = setupChrome({
  placeStatic: (root, page) => floats?.placeStatic(root, page),
  pageless: () => app.pageless,
  editor,
  paper,
  page: () => app.page,
  zoom: zoomScale,
  extensions: contentExtensions,
  author: () => me,
  markDirty,
  onSubEditor: (sub, kind) => {
    subEditor?.off('transaction', scheduleUI)
    subEditor?.off('update', markDirty)
    if (subEditor) floats?.untrack(subEditor)
    subEditor?.off('transaction', schedulePlace)
    if (sub) floats?.track(sub)
    sub?.on('transaction', schedulePlace)
    schedulePlace()
    subEditor = sub
    subKind = kind
    sub?.on('transaction', scheduleUI)
    // Typing in a header, footer or note is an edit to the document.
    sub?.on('update', markDirty)
    scheduleUI()
  },
})

floats = setupFloats({ paper, zoom: zoomScale, info: () => chrome.info(), pageAt: (y) => chrome.pageAt(y) })
floats.track(editor)
editor.on('transaction', schedulePlace)

function insertImageFiles(files?: FileList | null) {
  const images = Array.from(files ?? []).filter((f) => f.type.startsWith('image/'))
  if (!images.length) return false
  images.forEach(async (f) => insertImage(await api.readAsDataUrl(f)))
  return true
}

async function insertImage(src: string) {
  const size = await imageSize(src).catch(() => null)
  const p = cursorPage()
  const maxW = px(p.width - p.marginLeft - p.marginRight)
  const attrs: Record<string, unknown> = { src }
  if (size) {
    const w = Math.min(size.w, maxW)
    attrs.width = Math.round(w)
    attrs.height = Math.round((size.h * w) / size.w)
  }
  ed().chain().focus().insertContent({ type: 'image', attrs }).run()
}

function imageSize(src: string): Promise<{ w: number; h: number }> {
  return new Promise((resolve, reject) => {
    const img = new window.Image()
    img.onload = () => resolve({ w: img.naturalWidth, h: img.naturalHeight })
    img.onerror = reject
    img.src = src
  })
}

/** Replace the whole document; also resets undo history. */
function loadDocument(doc: any) {
  chrome.close()
  review.tracking = false
  // Build the node directly: setContent would drop the document's own attributes
  // (headers, footers, comments).
  let node
  try {
    node = editor.schema.nodeFromJSON(doc)
    node.check()
  } catch {
    editor.commands.setContent(doc, { emitUpdate: false })
    node = editor.state.doc
  }
  const state = EditorState.create({ doc: node, plugins: editor.state.plugins })
  editor.view.updateState(state)
  // The paper follows the new document's sections (an update event would do this, but none fires here).
  applySections()
  editor.commands.setTextSelection(1)
  workspace.scrollTop = 0
  editor.commands.focus('start')
  scheduleUI()
}

// ================================================================ document lifecycle

function markDirty() {
  app.revision++
  if (!app.dirty) {
    app.dirty = true
    updateTitle()
  }
}

function updateTitle() {
  $('#doc-name').textContent = app.name
  $('#save-state').textContent = app.dirty ? '• Edited' : app.path ? '• Saved' : ''
  void api.setWindowTitle(`${app.name} - Chaapa`)
}

let untitledCount = 1
async function confirmDiscard(): Promise<boolean> {
  if (!app.dirty) return true
  const choice = await api.askSaveChanges(app.name)
  if (choice === 'cancel') return false
  if (choice === 'save') return saveDocument(false)
  return true
}

async function newDocument() {
  if (!(await confirmDiscard())) return
  untitledCount++
  app.path = null
  app.name = `Document${untitledCount}`
  app.dirty = false
  app.page = { ...DEFAULT_PAGE }
  app.format = 'docx'
  app.md = null
  setMarkdownMode(false)
  setView(false)
  applyPage()
  loadDocument({ type: 'doc', content: [{ type: 'paragraph' }] })
  updateTitle()
}

async function openDocument(path?: string) {
  if (!(await confirmDiscard())) return
  try {
    const opened = path ? await api.openPath(path) : await api.openDialog()
    if (!opened) return
    showBusy(true)
    app.path = opened.path
    app.name = opened.name
    app.page = { ...DEFAULT_PAGE, ...opened.page }
    app.format = opened.format ?? 'docx'
    app.md = opened.md ?? null
    setMarkdownMode(app.format === 'md')
    setView(opened.view === 'pageless')
    applyPage()
    loadDocument(await renderMetafiles(opened.doc))
    app.dirty = false
    updateTitle()
  } catch (e) {
    await api.showError(`Could not open the document.\n\n${errorText(e)}`)
  } finally {
    showBusy(false)
  }
}

async function saveDocument(saveAs: boolean): Promise<boolean> {
  try {
    const target = await api.saveTarget(saveAs, app.path, app.name, app.format)
    if (!target) return false
    showBusy(true)
    // An open header, footer or note editor holds edits the document doesn't have yet.
    chrome.flush()
    // Snapshot first: the user can keep typing while images convert and the file is written.
    const revision = app.revision
    const json = editor.getJSON()
    const page = { ...app.page }
    const toMarkdown = target.format === 'md' && app.format !== 'md'
    if (toMarkdown) {
      // As Word does for plain text: say what will be lost, and let the user change their mind.
      const losses = await api.markdownLosses(json)
      if (losses.length) {
        showBusy(false)
        const go = await api.askToContinue(
          `Markdown can't keep some of this document: ${losses.join(', ')}.\n\nSave it as Markdown anyway? The document you have open will then be the Markdown file.`,
          'Save as Markdown',
        )
        if (!go) return false
        showBusy(true)
      }
    }
    // Markdown keeps a picture's own file (or web address); Word needs the picture itself.
    const doc = target.format === 'md' ? json : await normalizeImages(json)
    // Saved as Markdown again after a Word step, its pictures' files are still in the folder the
    // Markdown came from: say which, so they are copied if the new file is elsewhere.
    const md = target.format !== 'md' ? null : app.format === 'md' ? app.md : app.md?.base ? { base: app.md.base } : null
    const saved = await api.save(target, { doc, page, view: app.pageless ? 'pageless' : 'print', md })
    app.path = saved.path ?? app.path
    app.name = saved.name
    // Edited while it was being saved: the file doesn't have those edits.
    const edited = app.revision !== revision
    if (saved.format === 'md' && saved.reread) {
      app.md = saved.reread.md
      // Turned into Markdown: show what the file now holds, unless it was edited while saving
      // (those edits are kept, unsaved, and go into the file on the next save).
      if (toMarkdown && !edited) loadDocument(saved.reread.doc)
      else {
        followRenamedPictures(saved.reread.renamed ?? {})
        syncNoteCopies(json, saved.reread.doc)
      }
      if (toMarkdown) setView(true)
    }
    if (saved.format !== app.format) {
      app.format = saved.format
      // A Word document now; only where its pictures' files are is kept, for a later Markdown save.
      if (saved.format !== 'md') app.md = app.md?.base ? { base: app.md.base } : null
      setMarkdownMode(saved.format === 'md')
    }
    // Only mark clean if nothing changed since the snapshot.
    if (!edited) app.dirty = false
    updateTitle()
    return true
  } catch (e) {
    await api.showError(`Could not save the document.\n\n${errorText(e)}`)
    return false
  } finally {
    showBusy(false)
  }
}

/** A note referred to more than once has a copy at each reference; the file has one text for it,
 *  that of the copy that was edited. After a save, the other copies take that text too (each copy
 *  that hasn't changed since the save began: an edit made meanwhile is kept). */
function syncNoteCopies(snapshot: any, saved: any) {
  const notes = (doc: any) => {
    const out: any[] = []
    const walk = (v: any) => {
      if (Array.isArray(v)) v.forEach(walk)
      else if (v && typeof v === 'object') {
        if (v.type === 'footnote') out.push(v)
        else walk(v.content)
      }
    }
    walk(doc?.content)
    return out
  }
  const text = new Map<string, any>()
  const count = new Map<string, number>()
  for (const n of notes(saved)) if (n.attrs?.label && !text.has(n.attrs.label)) text.set(n.attrs.label, n.attrs.content)
  const before = notes(snapshot)
  for (const n of before) if (n.attrs?.label) count.set(n.attrs.label, (count.get(n.attrs.label) ?? 0) + 1)
  const tr = editor.state.tr
  let i = 0
  editor.state.doc.descendants((n, pos) => {
    if (n.type.name !== 'footnote') return
    const was = before[i++]
    const label = n.attrs.label
    if (!label || (count.get(label) ?? 0) < 2 || !text.has(label) || was?.attrs?.label !== label) return false
    const same = (a: any, b: any) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null)
    if (same(n.attrs.content, was.attrs.content) && !same(n.attrs.content, text.get(label))) tr.setNodeMarkup(pos, undefined, { ...n.attrs, content: text.get(label) })
    return false
  })
  if (tr.docChanged) editor.view.dispatch(tr.setMeta('addToHistory', false))
}

/** Saved into another folder, some pictures were saved under a new name: the document uses it
 *  from now on (not an edit, and not undoable). */
function followRenamedPictures(renamed: Record<string, string>) {
  if (!Object.keys(renamed).length) return
  const tr = editor.state.tr
  // Pictures in a note are in its content attribute.
  const inJson = (v: any): any =>
    Array.isArray(v) ? v.map(inJson)
    : v && typeof v === 'object'
      ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, k === 'attrs' && v.type === 'image' && renamed[(x as any)?.file] !== undefined ? { ...(x as any), file: renamed[(x as any).file] || null } : inJson(x)]))
      : v
  editor.state.doc.descendants((n, pos) => {
    if (n.type.name === 'image' && renamed[n.attrs.file] !== undefined) tr.setNodeMarkup(pos, undefined, { ...n.attrs, file: renamed[n.attrs.file] || null })
    if (n.attrs.content) {
      const content = inJson(n.attrs.content)
      if (JSON.stringify(content) !== JSON.stringify(n.attrs.content)) tr.setNodeMarkup(pos, undefined, { ...n.attrs, content })
    }
  })
  if (tr.docChanged) editor.view.dispatch(tr.setMeta('addToHistory', false))
}

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e))
const showBusy = (on: boolean) => document.body.style.setProperty('cursor', on ? 'progress' : '')

/** Word can't read WebP/SVG/remote images: convert them to embedded PNGs. */
async function normalizeImages(node: any): Promise<any> {
  if (Array.isArray(node)) {
    const kids = await Promise.all(node.map(normalizeImages))
    return kids.filter((k) => k !== null)
  }
  if (!node || typeof node !== 'object') return node
  if (node.type === 'image') {
    const src: string = node.attrs?.src || ''
    // EMF/WMF pictures are saved from their original bytes.
    if (node.attrs?.original || /^data:image\/(png|jpe?g|gif|bmp);base64,/i.test(src)) return node
    try {
      const png = await toPng(src)
      return { ...node, attrs: { ...node.attrs, src: png } }
    } catch {
      return null
    }
  }
  // Walk everything: headers, footers and notes hold pictures too.
  const out: any = {}
  for (const [k, v] of Object.entries(node)) out[k] = v && typeof v === 'object' ? await normalizeImages(v) : v
  return out
}

/** Draws EMF/WMF pictures (which browsers can't show) as SVG. */
async function renderMetafiles(doc: any): Promise<any> {
  const found: any[] = []
  const walk = (n: any) => {
    if (!n || typeof n !== 'object') return
    if (Array.isArray(n)) return n.forEach(walk)
    if (n.type === 'image' && /^(emf|emz|wmf|wmz)$/.test(n.attrs?.originalType ?? '') && n.attrs?.original) found.push(n)
    Object.values(n).forEach(walk)
  }
  walk(doc)
  for (const img of found) {
    try {
      img.attrs.src = await metafileToSvg(img.attrs.original, img.attrs.originalType, img.attrs.width || 200, img.attrs.height || 150)
    } catch (e) {
      console.warn('Could not draw metafile', e)
    }
  }
  return doc
}

async function metafileToSvg(b64: string, type: string, w: number, h: number): Promise<string> {
  let bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0))
  if (type.endsWith('z')) {
    const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'))
    bytes = new Uint8Array(await new Response(stream).arrayBuffer())
  }
  const lib: any = type.startsWith('e') ? await import('rtf.js/dist/EMFJS.bundle.min.js') : await import('rtf.js/dist/WMFJS.bundle.min.js')
  const mod = lib.default ?? lib
  mod.loggingEnabled?.(false)
  const Renderer = mod.Renderer
  const svg: SVGElement = new Renderer(bytes.buffer).render({ width: `${w}px`, height: `${h}px`, wExt: w, hExt: h, xExt: w, yExt: h, mapMode: 8 })
  svg.setAttribute('xmlns', 'http://www.w3.org/2000/svg')
  const text = new XMLSerializer().serializeToString(svg)
  return `data:image/svg+xml;base64,${btoa(unescape(encodeURIComponent(text)))}`
}

function toPng(src: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const img = new window.Image()
    img.crossOrigin = 'anonymous'
    img.onload = () => {
      const c = document.createElement('canvas')
      c.width = img.naturalWidth || 300
      c.height = img.naturalHeight || 150
      c.getContext('2d')!.drawImage(img, 0, 0, c.width, c.height)
      try {
        resolve(c.toDataURL('image/png'))
      } catch (e) {
        reject(e)
      }
    }
    img.onerror = reject
    img.src = src
  })
}

// ================================================================ page setup & zoom

// ================================================================ Markdown mode

/** What a Markdown file can't keep: its buttons are turned off for one. */
const MD_OFF = new Set([
  'alignLeft', 'alignCenter', 'alignRight', 'alignJustify', 'fontColor', 'highlight', 'growFont', 'shrinkFont',
  'header', 'footer', 'gotoHeader', 'gotoFooter', 'pageNumber', 'pageXofY', 'formatPageNumbers', 'titlePage', 'evenOdd', 'linkPrev',
  'textBox', 'endnote', 'pageBreak', 'keepRow', 'mergeCells', 'splitCell',
  'newComment', 'deleteComment', 'nextComment', 'prevComment',
  'trackChanges', 'acceptAll', 'acceptChange', 'rejectAll', 'rejectChange', 'nextChange', 'prevChange',
])
const MD_OFF_MENUS = new Set(['breaks-menu', 'color-menu', 'columns-menu', 'highlight-menu', 'margins-menu', 'orientation-menu', 'shading-menu', 'size-menu', 'spacing-menu'])
/** The formatting Markdown can write. */
const MD_MARKS = new Set(['bold', 'italic', 'strike', 'code', 'link', 'underline', 'subscript', 'superscript', 'rawHtml'])

function setMarkdownMode(on: boolean) {
  document.body.classList.toggle('md-mode', on)
  for (const el of $$<HTMLButtonElement>('[data-cmd], [data-menu], [data-wrap], [data-img-align]')) {
    const off = MD_OFF.has(el.dataset.cmd ?? '') || MD_OFF_MENUS.has(el.dataset.menu ?? '') || el.dataset.wrap !== undefined || el.dataset.imgAlign !== undefined
    if (on && off) {
      el.disabled = true
      el.dataset.mdOff = ''
    } else if (el.dataset.mdOff !== undefined) {
      el.disabled = false
      delete el.dataset.mdOff
    }
  }
  fontSelect.disabled = on
  sizeInput.disabled = on
  $('#st-format').hidden = !on
  if (on && review.tracking) review.tracking = false
  scheduleUI()
}

/** Pasted into a Markdown file: only what Markdown can keep. */
function markdownSlice(slice: Slice): Slice {
  const plain = (frag: Fragment): Fragment => {
    const out: PMNode[] = []
    frag.forEach((n) => {
      const marks = n.marks.filter((m) => MD_MARKS.has(m.type.name))
      if (n.isText) return out.push(n.mark(marks))
      const attrs = { ...n.attrs }
      for (const k of ['textAlign', 'lineHeight', 'spaceBefore', 'spaceAfter', 'backgroundColor', 'wrap', 'align', 'posX', 'posY', 'relX', 'relY', 'alignX', 'alignY']) if (k in attrs) attrs[k] = null
      if ('indent' in attrs) attrs.indent = 0
      out.push(n.type.create(attrs, plain(n.content), marks))
    })
    return Fragment.from(out)
  }
  return new Slice(plain(slice.content), slice.openStart, slice.openEnd)
}

/** Print Layout (pages) or Pageless (one continuous sheet). */
function setView(pageless: boolean) {
  if (app.pageless === pageless) return
  // An open header or footer has no page to stay on.
  if (pageless) chrome.close()
  app.pageless = pageless
  paper.classList.toggle('pageless', pageless)
  relayout()
  scheduleUI()
}

/** Runs `fn` in Print Layout: from Pageless, once the pages are laid out. */
function inPrintLayout(fn: () => void) {
  if (!app.pageless) return fn()
  setView(false)
  afterLayout(fn)
}

/** Runs `fn` after the next layout has been drawn (or shortly, if none comes). */
function afterLayout(fn: () => void) {
  let done = false
  const go = () => {
    if (done) return
    done = true
    window.removeEventListener('chaapa:layouted', go)
    requestAnimationFrame(() => requestAnimationFrame(fn))
  }
  window.addEventListener('chaapa:layouted', go)
  setTimeout(go, 400)
}

/** Printing is always in pages: Pageless view is left for the print and restored after it. */
function printDocument() {
  if (!app.pageless) return window.print()
  inPrintLayout(() => {
    window.print()
    setView(true)
  })
}

function applyPage() {
  applySections()
  relayout()
}

let sectionSig = ''
/**
 * The paper and printing follow the sections: the paper is as wide as the
 * widest page, starts with the first page's top margin, and the text area is
 * the last section's (other sections' blocks are moved by the difference).
 */
function applySections() {
  const p = app.page
  const doc = editor.state.doc
  const look = sectionLook(doc, p)
  const first = sectionsOf(doc, p)[0].page
  const sig = JSON.stringify([p, look, first])
  if (sig === sectionSig) return false
  sectionSig = sig
  paperW = look.width
  const root = document.documentElement.style
  root.setProperty('--page-w', `${p.width}in`)
  root.setProperty('--paper-w', `${look.width}px`)
  root.setProperty('--m-top', `${first.marginTop}in`)
  root.setProperty('--m-right', `${look.width - px(p.width) + px(p.marginRight)}px`)
  root.setProperty('--m-bottom', `${p.marginBottom}in`)
  root.setProperty('--m-left', `${p.marginLeft}in`)
  root.setProperty('--page-h', `${p.height}in`)
  // Printed, each block names its page size where sizes differ.
  const first0 = look.sizes[0] ?? p
  $('#page-style').textContent =
    `@page { size: ${(look.named ? first : first0).width}in ${(look.named ? first : first0).height}in; margin: 0; }` +
    (look.named ? look.sizes.map((z) => `@page ${pageName(z)} { size: ${z.width}in ${z.height}in; margin: 0; }`).join('') : '')
  return true
}

/** The sections the selection is in. */
function selectedSections() {
  const { from, to } = editor.state.selection
  return sectionsOf(editor.state.doc, app.page).filter((s, i, all) => (s.to >= from && s.from <= to) || (i === all.length - 1 && from >= s.from))
}

/** The page setup of the section the cursor is in. */
const cursorPage = (): PageProps => selectedSections()[0]?.page ?? app.page

const relayout = () => window.dispatchEvent(new Event('chaapa:relayout'))

/** Changes the page setup of the sections the selection is in. */
function setPage(change: Partial<PageSetup> | ((p: PageProps) => Partial<PageSetup>)) {
  const secs = selectedSections()
  const tr = editor.state.tr
  let last = false
  for (const s of secs) {
    const c = typeof change === 'function' ? change(s.page) : change
    // Choosing what a section already has changes nothing (and adds no undo step).
    if (Object.entries(c).every(([k, v]) => s.page[k as keyof PageProps] === v)) continue
    if (s.breakPos === null) {
      app.page = { ...app.page, ...c }
      last = true
    } else tr.setNodeMarkup(s.breakPos, undefined, { ...tr.doc.nodeAt(s.breakPos)!.attrs, ...c })
  }
  if (tr.docChanged) editor.view.dispatch(tr)
  if (last) {
    applyPage()
    markDirty()
  }
}

/** Ends the current section at the cursor; the new section starts on the next page or on this one. */
function insertSectionBreak(start: SectionStart) {
  // Headers, footers and notes have no sections.
  if (subEditor) return
  const { state } = editor
  const tr = state.tr
  if (!tr.selection.empty) tr.deleteSelection()
  const pos = tr.selection.from
  const $p = tr.doc.resolve(pos)
  const sec = sectionsOf(tr.doc, app.page).find((s) => pos >= s.from && pos <= s.to) ?? sectionsOf(tr.doc, app.page).at(-1)!
  // Splits what the cursor is in (paragraph, list, columns) down to the top level; a break
  // can't go inside a table or text box, so it goes after it.
  const splittable = ['paragraph', 'heading', 'columns', 'bulletList', 'orderedList', 'listItem', 'blockquote']
  let at = pos
  if ($p.depth > 0) {
    let atStart = $p.parentOffset === 0
    let atEnd = $p.parentOffset === $p.parent.content.size
    let ok = $p.parent.isTextblock
    for (let d = 1; d < $p.depth; d++) {
      if (!splittable.includes($p.node(d).type.name)) ok = false
      if ($p.index(d) !== 0) atStart = false
      if ($p.index(d) !== $p.node(d).childCount - 1) atEnd = false
    }
    if (!ok) at = $p.after(1)
    else if (atStart) at = $p.before(1)
    else if (atEnd) at = $p.after(1)
    else {
      tr.split(pos, $p.depth)
      at = pos + $p.depth
    }
  }
  const schema = state.schema
  // The first part keeps the section's own headers, footers and numbering; the
  // new section after it is linked to them and numbered on, as in Word.
  const k = sectionsOf(tr.doc, app.page).findIndex((s) => s.from === sec.from)
  const own = sectionHF(tr.doc, Math.max(0, k))
  tr.insert(at, schema.nodes.sectionBreak.create({ ...sec.page, start, ...own }))
  setSectionHF(tr, Math.max(0, k) + 1, HF_DEFAULTS)
  const after = at + 1
  // Keep a paragraph to type in after the break.
  const next = tr.doc.resolve(after).nodeAfter
  if (!next || next.type.name === 'sectionBreak') tr.insert(after, schema.nodes.paragraph.create())
  tr.setSelection(Selection.near(tr.doc.resolve(after), 1))
  editor.view.dispatch(tr.scrollIntoView())
  editor.view.focus()
}

/**
 * Sets text in columns. A range of text gets its own columns; with just a
 * cursor, the whole section it is in does. One column takes them away.
 */
function setColumns(count: number) {
  if (subEditor) return
  const { state } = editor
  const tr = state.tr
  let { from, to } = state.selection
  const { empty } = state.selection
  if (!empty) {
    // Nothing to do where the selection is all in columns of that number already.
    const touched: PMNode[] = []
    state.doc.forEach((node, pos) => {
      if (pos < to && pos + node.nodeSize > from) touched.push(node)
    })
    if (touched.every((n) => (n.type.name === 'columns' ? n.attrs.count : 1) === count || n.type.name === 'sectionBreak')) return
    // A selection inside columns changes only the blocks it covers: split the columns at its edges.
    const $to = tr.doc.resolve(to)
    if ($to.depth >= 2 && $to.node(1).type.name === 'columns' && $to.index(1) < $to.node(1).childCount - 1) tr.split($to.after(2), 1)
    const $from = tr.doc.resolve(from)
    if ($from.depth >= 2 && $from.node(1).type.name === 'columns' && $from.index(1) > 0) tr.split($from.before(2), 1)
    from = tr.mapping.map(from)
    to = tr.mapping.map(to, -1)
  }
  const doc = tr.doc
  // Positions below are in the split document; later steps map them on from here.
  const base = tr.steps.length
  const tops: { pos: number; node: PMNode }[] = []
  doc.forEach((node, pos) => tops.push({ pos, node }))
  const isEdge = (n: PMNode) => n.type.name === 'sectionBreak' || n.type.name === 'columns'
  let a: number
  let b: number
  if (empty) {
    let i = tops.findIndex((t) => from > t.pos && from < t.pos + t.node.nodeSize)
    if (i < 0) i = Math.max(0, tops.findIndex((t) => t.pos >= from))
    if (tops[i].node.type.name === 'sectionBreak' && i > 0) i--
    a = b = i
    if (!isEdge(tops[i].node)) {
      while (a > 0 && !isEdge(tops[a - 1].node)) a--
      while (b < tops.length - 1 && !isEdge(tops[b + 1].node)) b++
    }
  } else {
    a = tops.findIndex((t) => t.pos + t.node.nodeSize > from)
    b = tops.length - 1 - [...tops].reverse().findIndex((t) => t.pos < to)
  }
  // Runs of blocks between section breaks, last first so earlier positions stay put.
  const runs: { pos: number; end: number; items: typeof tops }[] = []
  for (let i = a; i <= b; i++) {
    const t = tops[i]
    if (t.node.type.name === 'sectionBreak') continue
    const last = runs.at(-1)
    if (last && last.end === t.pos) {
      last.end = t.pos + t.node.nodeSize
      last.items.push(t)
    } else runs.push({ pos: t.pos, end: t.pos + t.node.nodeSize, items: [t] })
  }
  const type = state.schema.nodes.columns
  for (const run of runs.reverse()) {
    if (run.items.length === 1 && run.items[0].node.type === type && count > 1) {
      tr.setNodeMarkup(run.pos, undefined, { ...run.items[0].node.attrs, count })
      continue
    }
    for (const t of [...run.items].reverse()) {
      if (t.node.type !== type) continue
      const range = new NodeRange(tr.doc.resolve(t.pos + 1), tr.doc.resolve(t.pos + t.node.nodeSize - 1), 1)
      tr.lift(range, 0)
    }
    if (count > 1) {
      const end = tr.mapping.slice(base).map(run.end)
      tr.wrap(new NodeRange(tr.doc.resolve(run.pos), tr.doc.resolve(end), 0), [{ type, attrs: { count, space: 0.5 } }])
    }
  }
  if (tr.docChanged) editor.view.dispatch(tr.scrollIntoView())
  editor.view.focus()
}

function setZoom(z: number) {
  app.zoom = Math.round(Math.min(300, Math.max(25, z)))
  zoomBox.style.zoom = String(app.zoom / 100)
  $<HTMLInputElement>('#zoom-range').value = String(app.zoom)
  $('#zoom-label').textContent = `${app.zoom}%`
  relayout()
}

workspace.addEventListener(
  'wheel',
  (e) => {
    if (!e.ctrlKey) return
    e.preventDefault()
    setZoom(app.zoom + (e.deltaY < 0 ? 10 : -10))
  },
  { passive: false },
)
$<HTMLInputElement>('#zoom-range').addEventListener('input', (e) => setZoom(Number((e.target as HTMLInputElement).value)))
window.addEventListener('resize', relayout)

// Clicking the grey area or page margins puts the caret in the document.
workspace.addEventListener('mousedown', (e) => {
  const t = e.target as HTMLElement
  const onPaper = t === paper || t.id === 'page-layer' || !!t.closest('#sheet-layer')
  if (t === workspace || t === zoomBox || onPaper) {
    e.preventDefault()
    const below = onPaper ? e.clientY > paper.getBoundingClientRect().top + 40 : true
    editor.commands.focus(below ? 'end' : 'start')
  }
})

// ================================================================ text formatting helpers

function currentBlock() {
  const { $from } = ed().state.selection
  for (let d = $from.depth; d > 0; d--) {
    const n = $from.node(d)
    if (n.type.name === 'paragraph' || n.type.name === 'heading') return n
  }
  return null
}

function currentFontSize(): number {
  const s = ed().getAttributes('textStyle').fontSize as string | undefined
  if (s) return s.endsWith('px') ? parseFloat(s) * 0.75 : parseFloat(s)
  const b = currentBlock()
  return b?.type.name === 'heading' ? HEADING_SIZES[b.attrs.level] ?? 11 : 11
}

function currentFont(): string {
  const f = ed().getAttributes('textStyle').fontFamily as string | undefined
  if (f) return f.split(',')[0].replace(/["']/g, '').trim()
  return currentBlock()?.type.name === 'heading' ? 'Calibri Light' : DEFAULT_FONT
}

function setFontSize(pt: number) {
  if (!pt || pt < 1 || pt > 1638) return
  ed().chain().focus().setFontSize(`${pt}pt`).run()
}

function stepFont(dir: 1 | -1) {
  const cur = currentFontSize()
  const next = dir > 0 ? FONT_SIZES.find((s) => s > cur) ?? cur + 10 : [...FONT_SIZES].reverse().find((s) => s < cur) ?? Math.max(1, cur - 1)
  setFontSize(next)
}

function setStyle(style: string) {
  const c = ed().chain().focus()
  if (style === 'p') c.setParagraph().run()
  else c.setHeading({ level: Number(style.slice(1)) as 1 | 2 | 3 | 4 | 5 | 6 }).run()
}

function clearFormatting() {
  const c = ed().chain().focus().unsetAllMarks()
  if (currentBlock()?.type.name === 'heading') c.setParagraph()
  c.unsetTextAlign().setLineSpacing(null).setParagraphSpacing(null, null).run()
}

function setAlign(a: 'left' | 'center' | 'right' | 'justify') {
  ed().chain().focus().setTextAlign(a).run()
}

// ================================================================ commands

const commands: Record<string, () => unknown> = {
  new: newDocument,
  open: () => openDocument(),
  save: () => saveDocument(false),
  saveAs: () => saveDocument(true),
  print: () => printDocument(),
  undo: () => ed().chain().focus().undo().run(),
  redo: () => ed().chain().focus().redo().run(),
  cut: () => {
    ed().commands.focus()
    document.execCommand('cut')
  },
  copy: () => {
    ed().commands.focus()
    document.execCommand('copy')
  },
  paste: async () => {
    ed().commands.focus()
    try {
      const items = await navigator.clipboard.read()
      for (const item of items) {
        const img = item.types.find((t) => t.startsWith('image/'))
        if (img) return insertImage(await api.readAsDataUrl(await item.getType(img)))
        if (item.types.includes('text/html')) return editor.commands.insertContent(await (await item.getType('text/html')).text())
        if (item.types.includes('text/plain')) {
          const text = await (await item.getType('text/plain')).text()
          return ed().commands.command(({ tr }) => (tr.insertText(text), true))
        }
      }
    } catch {
      await api.showError('Paste from the ribbon is blocked here. Use Ctrl+V instead.')
    }
  },
  bold: () => ed().chain().focus().toggleBold().run(),
  italic: () => ed().chain().focus().toggleItalic().run(),
  underline: () => ed().chain().focus().toggleUnderline().run(),
  strike: () => ed().chain().focus().toggleStrike().run(),
  subscript: () => ed().chain().focus().unsetSuperscript().toggleSubscript().run(),
  superscript: () => ed().chain().focus().unsetSubscript().toggleSuperscript().run(),
  growFont: () => stepFont(1),
  shrinkFont: () => stepFont(-1),
  clearFormat: clearFormatting,
  fontColor: () => ed().chain().focus().setColor(app.fontColor).run(),
  highlight: () => ed().chain().focus().toggleHighlight({ color: app.highlight }).run(),
  bulletList: () => ed().chain().focus().toggleBulletList().run(),
  taskList: () => ed().chain().focus().toggleTaskList().run(),
  blockquote: () => ed().chain().focus().toggleBlockquote().run(),
  codeBlock: () => ed().chain().focus().toggleCodeBlock().run(),
  code: () => ed().chain().focus().toggleCode().run(),
  orderedList: () => ed().chain().focus().toggleOrderedList().run(),
  indent: () => ed().chain().focus().indent().run(),
  outdent: () => ed().chain().focus().outdent().run(),
  alignLeft: () => setAlign('left'),
  alignCenter: () => setAlign('center'),
  alignRight: () => setAlign('right'),
  alignJustify: () => setAlign('justify'),
  find: () => openFind(false),
  replace: () => openFind(true),
  selectAll: () => ed().chain().focus().selectAll().run(),
  pageBreak: () => ed().chain().focus().setPageBreak().run(),
  image: async () => {
    const src = await api.pickImage()
    if (src) await insertImage(src)
  },
  link: openLinkDialog,
  hr: () => ed().chain().focus().setHorizontalRule().run(),
  date: () => {
    const text = new Date().toLocaleDateString(undefined, { year: 'numeric', month: 'long', day: 'numeric' })
    ed().chain().focus().command(({ tr }) => (tr.insertText(text), true)).run()
  },
  zoomIn: () => setZoom(app.zoom + 10),
  zoomOut: () => setZoom(app.zoom - 10),
  zoom100: () => setZoom(100),
  printLayout: () => setView(false),
  pageless: () => setView(true),
  pageWidth: () => setZoom(((workspace.clientWidth - 48) / paperW) * 100),
  rowAbove: () => ed().chain().focus().addRowBefore().run(),
  rowBelow: () => ed().chain().focus().addRowAfter().run(),
  colLeft: () => ed().chain().focus().addColumnBefore().run(),
  colRight: () => ed().chain().focus().addColumnAfter().run(),
  deleteRow: () => ed().chain().focus().deleteRow().run(),
  deleteCol: () => ed().chain().focus().deleteColumn().run(),
  deleteTable: () => ed().chain().focus().deleteTable().run(),
  mergeCells: () => ed().chain().focus().mergeCells().run(),
  splitCell: () => ed().chain().focus().splitCell().run(),
  headerRow: () => ed().chain().focus().toggleHeaderRow().run(),
  keepRow: () => toggleKeepRow(),

  // Insert
  // Headers and footers are on pages: Pageless view goes back to Print Layout first, as in Word.
  header: () => inPrintLayout(() => chrome.editHeaderFooter('header', chrome.pageOfSelection())),
  footer: () => inPrintLayout(() => chrome.editHeaderFooter('footer', chrome.pageOfSelection())),
  pageNumber: () => inPrintLayout(() => insertPageNumber(false)),
  pageXofY: () => inPrintLayout(() => insertPageNumber(true)),
  textBox: () =>
    editor
      .chain()
      .focus()
      .insertContent({ type: 'textBox', attrs: { width: 240 }, content: [{ type: 'paragraph', content: [{ type: 'text', text: 'Type text here' }] }] })
      .run(),
  footnote: () => chrome.insertNote('footnote'),
  endnote: () => chrome.insertNote('endnote'),

  // Header & Footer
  closeHF: () => (chrome.close(), editor.commands.focus()),
  titlePage: () => toggleLayoutFlag('titlePage'),
  evenOdd: () => toggleLayoutFlag('evenOdd'),
  gotoHeader: () => switchHF('header'),
  gotoFooter: () => switchHF('footer'),
  linkPrev: () => {
    const o = chrome.openHF()
    if (o) chrome.setLinked(!o.linked)
  },
  formatPageNumbers: () => openPageNumberDialog(),

  // Review
  newComment: () => chrome.newComment(),
  deleteComment: () => chrome.deleteComment(),
  prevComment: () => chrome.gotoComment(-1),
  nextComment: () => chrome.gotoComment(1),
  trackChanges: () => {
    review.tracking = !review.tracking
    scheduleUI()
  },
  acceptChange: () => applyReview(true, false),
  acceptAll: () => applyReview(true, true),
  rejectChange: () => applyReview(false, false),
  rejectAll: () => applyReview(false, true),
  prevChange: () => gotoChange(-1),
  nextChange: () => gotoChange(1),
}

/** Puts a page number (or "Page X of Y") in the footer, or at the caret in an open header/footer. */
function insertPageNumber(ofTotal: boolean) {
  const content = ofTotal
    ? [{ type: 'text', text: 'Page ' }, { type: 'field', attrs: { kind: 'page' } }, { type: 'text', text: ' of ' }, { type: 'field', attrs: { kind: 'pages' } }]
    : [{ type: 'field', attrs: { kind: 'page' } }]
  if (!subEditor || (subKind !== 'header' && subKind !== 'footer')) chrome.editHeaderFooter('footer', chrome.pageOfSelection())
  const sub = subEditor as Editor | null
  if (!sub) return
  const empty = !sub.state.doc.textContent.trim() && !sub.state.doc.firstChild?.childCount
  if (empty) {
    sub.commands.setContent({ type: 'doc', content: [{ type: 'paragraph', attrs: { textAlign: 'center' }, content }] })
    sub.commands.focus('end')
  } else sub.chain().focus().insertContent(content).run()
}

/** The section whose headers and numbering the ribbon changes: the open header's, or the cursor's. */
function hfSection() {
  const o = chrome.openHF()
  if (o) return o.sec
  const all = sectionsOf(editor.state.doc, app.page)
  const s = selectedSections()[0]
  return Math.max(0, s ? all.findIndex((x) => x.from === s.from) : 0)
}

/** Runs a change that can alter which header or footer a page shows: an open one is
 *  saved and closed first, then the one its page now shows is opened in its place. */
function reopeningHF(change: () => void) {
  const open = chrome.current()
  const slot = open && (open.kind === 'header' || open.kind === 'footer') ? open.kind : null
  const page = open ? Number(open.host.dataset.page ?? 0) : 0
  chrome.close()
  change()
  if (slot) requestAnimationFrame(() => chrome.editHeaderFooter(slot, page))
}

function toggleLayoutFlag(flag: 'titlePage' | 'evenOdd') {
  // Different First Page belongs to a section; Different Odd & Even to the document.
  const sec = hfSection()
  reopeningHF(() => {
    if (flag === 'titlePage') editor.view.dispatch(setSectionHF(editor.state.tr, sec, { titlePage: !sectionHF(editor.state.doc, sec).titlePage }))
    else editor.view.dispatch(editor.state.tr.setDocAttribute(flag, !editor.state.doc.attrs[flag]))
  })
}

function switchHF(slot: 'header' | 'footer') {
  const open = chrome.current()
  const page = open ? Number(open.host.dataset.page ?? 0) : chrome.pageOfSelection()
  chrome.editHeaderFooter(slot, page)
}

function applyReview(accept: boolean, all: boolean) {
  const tr = resolveChanges(editor.state, accept, all)
  if (tr) editor.view.dispatch(tr)
  editor.commands.focus()
  if (!all && tr) gotoChange(1)
}

function gotoChange(dir: 1 | -1) {
  const changes = collectChanges(editor.state.doc)
  if (!changes.length) return
  const { from, to } = editor.state.selection
  const next =
    dir > 0
      ? changes.find((c) => c.from >= to && c.from !== from) ?? changes[0]
      : [...changes].reverse().find((c) => c.to <= from && c.from !== from) ?? changes[changes.length - 1]
  editor.chain().focus().setTextSelection({ from: next.from, to: next.to }).scrollIntoView().run()
}

// Ribbon buttons keep the editor's selection: act on click, never take focus.
document.addEventListener('mousedown', (e) => {
  const b = (e.target as HTMLElement).closest('button')
  if (b && !b.closest('.dialog') && !b.closest('#findbar')) e.preventDefault()
})
$$('[data-cmd]').forEach((b) => b.addEventListener('click', () => void commands[b.dataset.cmd!]?.()))
$$('[data-style]').forEach((b) => b.addEventListener('click', () => setStyle(b.dataset.style!)))
/** The floating object the Picture tab acts on: a selected picture, or the text box the cursor is in. */
const floatType = () => (ed().isActive('image') ? 'image' : 'textBox')
const NO_POSITION = { posX: null, posY: null, relX: null, relY: null, alignX: null, alignY: null }
$$('[data-wrap]').forEach((b) =>
  b.addEventListener('click', () => {
    const type = floatType()
    const wrap = b.dataset.wrap === 'inline' ? null : b.dataset.wrap
    const align = wrap ? ed().getAttributes(type).align ?? (wrap === 'topBottom' ? 'center' : 'right') : null
    // In line with the text, it has no place on the page.
    ed().chain().focus().updateAttributes(type, wrap ? { wrap, align } : { wrap, align, ...NO_POSITION }).run()
  }),
)
$$('[data-img-align]').forEach((b) =>
  b.addEventListener('click', () => {
    const type = floatType()
    const a = ed().getAttributes(type)
    // Left, center or right of the column replaces an exact offset across the page.
    ed().chain().focus().updateAttributes(type, { align: b.dataset.imgAlign, wrap: a.wrap ?? 'square', posX: null, alignX: null, relX: null }).run()
  }),
)

// ================================================================ tabs

function showTab(name: string) {
  $$('.tab').forEach((t) => t.classList.toggle('active', t.dataset.tab === name))
  $$('.panel').forEach((p) => p.classList.toggle('active', p.dataset.panel === name))
  closeMenus()
}
$$('.tab').forEach((t) => t.addEventListener('click', () => showTab(t.dataset.tab!)))

// ================================================================ font & size controls

const fontSelect = $<HTMLSelectElement>('#font-family')
for (const f of FONTS) fontSelect.add(new Option(f, f))
Array.from(fontSelect.options).forEach((o) => (o.style.fontFamily = `'${o.value}'`))
fontSelect.addEventListener('change', () => {
  ed().chain().focus().setFontFamily(fontSelect.value).run()
})
const sizeInput = $<HTMLInputElement>('#font-size')
$('#font-sizes').append(...FONT_SIZES.map((s) => new Option(String(s))))
sizeInput.addEventListener('change', () => setFontSize(parseFloat(sizeInput.value)))
sizeInput.addEventListener('keydown', (e) => {
  if (e.key === 'Enter') {
    setFontSize(parseFloat(sizeInput.value))
    ed().commands.focus()
  }
  if (e.key === 'Escape') ed().commands.focus()
})
sizeInput.addEventListener('focus', () => sizeInput.select())

// ================================================================ menus

let openMenuEl: HTMLElement | null = null
function closeMenus() {
  openMenuEl?.classList.remove('open')
  openMenuEl = null
}
function openMenu(id: string, anchor: HTMLElement) {
  const m = document.getElementById(id)!
  if (openMenuEl === m) return closeMenus()
  closeMenus()
  onMenuOpen[id]?.()
  m.classList.add('open')
  const r = anchor.getBoundingClientRect()
  const left = Math.min(r.left, window.innerWidth - m.offsetWidth - 8)
  m.style.left = `${Math.max(4, left)}px`
  m.style.top = `${r.bottom + 2}px`
  openMenuEl = m
}
$$('[data-menu]').forEach((b) =>
  b.addEventListener('click', (e) => {
    e.stopPropagation()
    openMenu(b.dataset.menu!, b.closest('.split') ?? b)
  }),
)
document.addEventListener('mousedown', (e) => {
  if (openMenuEl && !openMenuEl.contains(e.target as Node) && !(e.target as HTMLElement).closest('[data-menu]')) closeMenus()
})

const onMenuOpen: Record<string, () => void> = {
  'spacing-menu': () => {
    const b = currentBlock()
    const line = b?.attrs.lineHeight ?? '1.08'
    $$('#spacing-menu [data-line]').forEach((x) => x.classList.toggle('on', Number(x.dataset.line) === Number(line)))
    const before = b?.attrs.spaceBefore ?? (b?.type.name === 'heading' ? 12 : 0)
    const after = b?.attrs.spaceAfter ?? 8
    $('[data-para-space="before"]').textContent = before > 0 ? 'Remove Space Before Paragraph' : 'Add Space Before Paragraph'
    $('[data-para-space="after"]').textContent = after > 0 ? 'Remove Space After Paragraph' : 'Add Space After Paragraph'
  },
  'margins-menu': () => {
    const p = cursorPage()
    $$('#margins-menu [data-margins]').forEach((x) => {
      const [t, l, b, r] = x.dataset.margins!.split(',').map(Number)
      x.classList.toggle('on', t === p.marginTop && l === p.marginLeft && b === p.marginBottom && r === p.marginRight)
    })
  },
  'orientation-menu': () => {
    const p = cursorPage()
    const land = p.width > p.height
    $$('#orientation-menu [data-orient]').forEach((x) => x.classList.toggle('on', (x.dataset.orient === 'landscape') === land))
  },
  'columns-menu': () => {
    const { $from } = editor.state.selection
    const cols = $from.depth > 0 && $from.node(1).type.name === 'columns' ? $from.node(1).attrs.count : 1
    $$('#columns-menu [data-columns]').forEach((x) => x.classList.toggle('on', Number(x.dataset.columns) === cols))
  },
  'size-menu': () => {
    const p = cursorPage()
    const [a, b] = [Math.min(p.width, p.height), Math.max(p.width, p.height)]
    $$('#size-menu [data-size]').forEach((x) => {
      const [w, h] = x.dataset.size!.split(',').map(Number)
      x.classList.toggle('on', Math.abs(w - a) < 0.02 && Math.abs(h - b) < 0.02)
    })
  },
}

$$('#spacing-menu [data-line]').forEach((b) =>
  b.addEventListener('click', () => {
    ed().chain().focus().setLineSpacing(b.dataset.line!).run()
    closeMenus()
  }),
)
$$('#spacing-menu [data-para-space]').forEach((b) =>
  b.addEventListener('click', () => {
    const blk = currentBlock()
    const before = blk?.attrs.spaceBefore ?? (blk?.type.name === 'heading' ? 12 : 0)
    const after = blk?.attrs.spaceAfter ?? 8
    if (b.dataset.paraSpace === 'before') ed().chain().focus().setParagraphSpacing(before > 0 ? 0 : 12, blk?.attrs.spaceAfter ?? null).run()
    else ed().chain().focus().setParagraphSpacing(blk?.attrs.spaceBefore ?? null, after > 0 ? 0 : 8).run()
    closeMenus()
  }),
)
$$('#margins-menu [data-margins]').forEach((b) =>
  b.addEventListener('click', () => {
    const [marginTop, marginLeft, marginBottom, marginRight] = b.dataset.margins!.split(',').map(Number)
    setPage({ marginTop, marginLeft, marginBottom, marginRight })
    closeMenus()
  }),
)
$$('#orientation-menu [data-orient]').forEach((b) =>
  b.addEventListener('click', () => {
    const land = b.dataset.orient === 'landscape'
    setPage(({ width, height }) => (land !== width > height ? { width: height, height: width } : {}))
    closeMenus()
  }),
)
$$('#size-menu [data-size]').forEach((b) =>
  b.addEventListener('click', () => {
    const [w, h] = b.dataset.size!.split(',').map(Number)
    setPage((p) => (p.width > p.height ? { width: h, height: w } : { width: w, height: h }))
    closeMenus()
  }),
)

$$('#columns-menu [data-columns]').forEach((b) =>
  b.addEventListener('click', () => {
    closeMenus()
    setColumns(Number(b.dataset.columns))
  }),
)
$$('#breaks-menu [data-break]').forEach((b) =>
  b.addEventListener('click', () => {
    closeMenus()
    const kind = b.dataset.break!
    if (kind === 'page') ed().chain().focus().setPageBreak().run()
    else insertSectionBreak(kind as SectionStart)
  }),
)

// ---- colour palettes
const THEME = ['#ffffff', '#000000', '#e7e6e6', '#44546a', '#4472c4', '#ed7d31', '#a5a5a5', '#ffc000', '#5b9bd5', '#70ad47']
const STANDARD = ['#c00000', '#ff0000', '#ffc000', '#ffff00', '#92d050', '#00b050', '#00b0f0', '#0070c0', '#002060', '#7030a0']
const HIGHLIGHTS = ['#ffff00', '#00ff00', '#00ffff', '#ff00ff', '#0000ff', '#ff0000', '#000080', '#008080', '#008000', '#800080', '#800000', '#808000', '#808080', '#c0c0c0', '#000000']

function mix(hex: string, target: number, amount: number) {
  const n = parseInt(hex.slice(1), 16)
  const ch = [n >> 16, (n >> 8) & 255, n & 255].map((c) => Math.round(c + (target - c) * amount))
  return '#' + ch.map((c) => c.toString(16).padStart(2, '0')).join('')
}

function themeGrid(): string[] {
  // Same layout as Word: base row, then 80/60/40% lighter and 25/50% darker.
  // White and black get their own grey steps.
  const steps: [number, number][] = [[255, 0.8], [255, 0.6], [255, 0.4], [0, 0.25], [0, 0.5]]
  const whiteSteps = [0.05, 0.15, 0.25, 0.35, 0.5]
  const blackSteps = [0.5, 0.35, 0.25, 0.15, 0.05]
  const rows = [THEME]
  steps.forEach(([target, amount], r) => {
    rows.push(THEME.map((c, i) => (i === 0 ? mix(c, 0, whiteSteps[r]) : i === 1 ? mix(c, 255, blackSteps[r]) : mix(c, target, amount))))
  })
  return rows.flat()
}

function buildPalette(menuId: string, opts: { title: string; colors: string[]; standard?: boolean; noneLabel: string; onPick: (c: string | null) => void }) {
  const m = document.getElementById(menuId)!
  const section = (title: string, colors: string[]) => {
    const t = document.createElement('div')
    t.className = 'palette-title'
    t.textContent = title
    const g = document.createElement('div')
    g.className = 'palette'
    for (const c of colors) {
      const b = document.createElement('button')
      b.style.background = c
      b.title = c
      b.addEventListener('click', () => {
        opts.onPick(c)
        closeMenus()
      })
      g.appendChild(b)
    }
    m.append(t, g)
  }
  section(opts.title, opts.colors)
  if (opts.standard) section('Standard Colors', STANDARD)
  const none = document.createElement('button')
  none.className = 'menu-action'
  none.innerHTML = `<span class="chip"></span>${opts.noneLabel}`
  none.addEventListener('click', () => {
    opts.onPick(null)
    closeMenus()
  })
  m.append(none)
  if (opts.standard) {
    const more = document.createElement('label')
    more.className = 'menu-action'
    more.innerHTML = '<input type="color" /> More Colors...'
    more.querySelector('input')!.addEventListener('change', (e) => {
      opts.onPick((e.target as HTMLInputElement).value)
      closeMenus()
    })
    m.append(more)
  }
}

buildPalette('color-menu', {
  title: 'Theme Colors',
  colors: themeGrid(),
  standard: true,
  noneLabel: 'Automatic',
  onPick: (c) => {
    if (c) {
      app.fontColor = c
      $('#color-swatch').style.background = c
      ed().chain().focus().setColor(c).run()
    } else ed().chain().focus().unsetColor().run()
  },
})
buildPalette('highlight-menu', {
  title: 'Highlight Colors',
  colors: HIGHLIGHTS,
  noneLabel: 'No Color',
  onPick: (c) => {
    if (c) {
      app.highlight = c
      $('#highlight-swatch').style.background = c
      ed().chain().focus().setHighlight({ color: c }).run()
    } else ed().chain().focus().unsetHighlight().run()
  },
})
buildPalette('shading-menu', {
  title: 'Theme Colors',
  colors: themeGrid(),
  standard: true,
  noneLabel: 'No Color',
  onPick: (c) => ed().chain().focus().setCellAttribute('backgroundColor', c).run(),
})
$('#color-swatch').style.background = app.fontColor
$('#highlight-swatch').style.background = app.highlight

// ---- table size picker
{
  const grid = $('#table-grid')
  const label = $('#grid-label')
  const cells: HTMLElement[] = []
  for (let r = 1; r <= 8; r++)
    for (let c = 1; c <= 10; c++) {
      const d = document.createElement('div')
      d.dataset.r = String(r)
      d.dataset.c = String(c)
      cells.push(d)
      grid.appendChild(d)
    }
  grid.addEventListener('mouseover', (e) => {
    const t = e.target as HTMLElement
    if (!t.dataset.r) return
    const R = +t.dataset.r!
    const C = +t.dataset.c!
    cells.forEach((d) => d.classList.toggle('hl', +d.dataset.r! <= R && +d.dataset.c! <= C))
    label.textContent = `${C}x${R} Table`
  })
  grid.addEventListener('mouseleave', () => {
    cells.forEach((d) => d.classList.remove('hl'))
    label.textContent = 'Insert Table'
  })
  grid.addEventListener('click', (e) => {
    const t = e.target as HTMLElement
    if (!t.dataset.r) return
    ed().chain().focus().insertTable({ rows: +t.dataset.r!, cols: +t.dataset.c!, withHeaderRow: false }).run()
    closeMenus()
  })
}

// ================================================================ link dialog

const backdrop = $('#modal-backdrop')
const linkText = $<HTMLInputElement>('#link-text')
const linkUrl = $<HTMLInputElement>('#link-url')
let linkRange: { from: number; to: number } | null = null

function openLinkDialog() {
  $('#link-dialog').hidden = false
  $('#pagenum-dialog').hidden = true
  if (ed().isActive('link')) ed().chain().extendMarkRange('link').run()
  const { from, to } = ed().state.selection
  linkRange = { from, to }
  linkText.value = ed().state.doc.textBetween(from, to, ' ')
  linkUrl.value = ed().getAttributes('link').href ?? ''
  $('#link-remove').hidden = !ed().isActive('link')
  backdrop.hidden = false
  ;(linkText.value ? linkUrl : linkText).focus()
}
function closeLinkDialog() {
  backdrop.hidden = true
  ed().commands.focus()
}
$('#link-dialog').addEventListener('submit', (e) => {
  e.preventDefault()
  let href = linkUrl.value.trim()
  if (!href || !linkRange) return closeLinkDialog()
  if (!/^[a-z][a-z0-9+.-]*:/i.test(href)) href = href.includes('@') && !href.includes('/') ? `mailto:${href}` : `https://${href}`
  const text = linkText.value || href
  const { from, to } = linkRange
  const current = ed().state.doc.textBetween(from, to, ' ')
  const c = ed().chain().focus().setTextSelection({ from, to })
  if (text !== current) c.insertContent({ type: 'text', text, marks: [{ type: 'link', attrs: { href } }] })
  else c.setLink({ href })
  c.run()
  closeLinkDialog()
})
$('#link-cancel').addEventListener('click', closeLinkDialog)

// ================================================================ page number format

let pageNumSection = 0
function openPageNumberDialog() {
  pageNumSection = hfSection()
  const p = sectionHF(editor.state.doc, pageNumSection)
  $<HTMLSelectElement>('#pagenum-format').value = p.pageFormat ?? 'decimal'
  $<HTMLInputElement>(p.pageStart == null ? '#pagenum-continue' : '#pagenum-at').checked = true
  $<HTMLInputElement>('#pagenum-start').value = String(p.pageStart ?? 1)
  $('#link-dialog').hidden = true
  $('#pagenum-dialog').hidden = false
  backdrop.hidden = false
  $<HTMLSelectElement>('#pagenum-format').focus()
}
function closePageNumberDialog() {
  backdrop.hidden = true
  ed().commands.focus()
}
$('#pagenum-start').addEventListener('focus', () => ($<HTMLInputElement>('#pagenum-at').checked = true))
$('#pagenum-dialog').addEventListener('submit', (e) => {
  e.preventDefault()
  const fmt = $<HTMLSelectElement>('#pagenum-format').value
  const n = Math.round(Number($<HTMLInputElement>('#pagenum-start').value))
  const start = $<HTMLInputElement>('#pagenum-at').checked && Number.isFinite(n) ? Math.max(0, Math.min(9999, n)) : null
  const patch = { pageFormat: fmt === 'decimal' ? null : fmt, pageStart: start }
  const now = sectionHF(editor.state.doc, pageNumSection)
  closePageNumberDialog()
  // A new start can turn a page from odd to even: the open header or footer follows it.
  if (now.pageFormat !== patch.pageFormat || now.pageStart !== patch.pageStart) reopeningHF(() => editor.view.dispatch(setSectionHF(editor.state.tr, pageNumSection, patch)))
})
$('#pagenum-cancel').addEventListener('click', closePageNumberDialog)
$('#link-remove').addEventListener('click', () => {
  ed().chain().focus().extendMarkRange('link').unsetLink().run()
  closeLinkDialog()
})

// ================================================================ find & replace

const findbar = $('#findbar')
const findInput = $<HTMLInputElement>('#find-input')
const replaceInput = $<HTMLInputElement>('#replace-input')
const searchState = () => searchKey.getState(editor.state) as SearchState

function setSearch(meta: Partial<SearchState>) {
  editor.view.dispatch(editor.state.tr.setMeta(searchKey, meta).setMeta('addToHistory', false))
  updateFindCount()
}

function updateFindCount() {
  const s = searchState()
  $('#find-count').textContent = !s.query ? '' : s.matches.length ? `${s.current + 1} of ${s.matches.length}` : 'No results'
}

function openFind(withReplace: boolean) {
  findbar.hidden = false
  $('#replace-row').hidden = !withReplace
  const { from, to, empty } = editor.state.selection
  const sel = empty ? '' : editor.state.doc.textBetween(from, to, ' ')
  if (sel && sel.length < 200 && !sel.includes('\n')) findInput.value = sel
  findInput.focus()
  findInput.select()
  setSearch({ query: findInput.value })
}

function closeFind() {
  findbar.hidden = true
  setSearch({ query: '' })
  ed().commands.focus()
}

function goToMatch(delta: number) {
  const s = searchState()
  if (!s.matches.length) return
  const current = (s.current + delta + s.matches.length) % s.matches.length
  const m = s.matches[current]
  const tr = editor.state.tr.setSelection(TextSelection.create(editor.state.doc, m.from, m.to)).setMeta(searchKey, { current }).scrollIntoView()
  editor.view.dispatch(tr)
  updateFindCount()
}

findInput.addEventListener('input', () => setSearch({ query: findInput.value }))
findInput.addEventListener('keydown', (e) => {
  if (e.key === 'Enter') {
    e.preventDefault()
    goToMatch(e.shiftKey ? -1 : searchState().current === -1 ? 0 : 1)
  }
})
replaceInput.addEventListener('keydown', (e) => {
  if (e.key === 'Enter') {
    e.preventDefault()
    replaceOne()
  }
})

function replaceOne() {
  const s = searchState()
  const m = s.matches[s.current]
  if (!m) return
  const tr = editor.state.tr.insertText(replaceInput.value, m.from, m.to).setMeta(searchKey, { current: s.current })
  editor.view.dispatch(tr)
  updateFindCount()
  goToMatch(0)
}

function replaceAll() {
  const s = searchState()
  if (!s.matches.length) return
  const tr = editor.state.tr
  for (const m of [...s.matches].reverse()) tr.insertText(replaceInput.value, m.from, m.to)
  editor.view.dispatch(tr)
  const n = s.matches.length
  updateFindCount()
  $('#find-count').textContent = `Replaced ${n}`
}

$$('[data-find]').forEach((b) =>
  b.addEventListener('click', () => {
    switch (b.dataset.find) {
      case 'next':
        return goToMatch(1)
      case 'prev':
        return goToMatch(-1)
      case 'case':
        b.classList.toggle('on')
        return setSearch({ matchCase: b.classList.contains('on') })
      case 'replace':
        return replaceOne()
      case 'replaceAll':
        return replaceAll()
      case 'close':
        return closeFind()
    }
  }),
)

// ================================================================ toolbar state

let uiFrame = 0
function scheduleUI() {
  if (!uiFrame) uiFrame = requestAnimationFrame(updateUI)
}

/** Shows or hides a contextual ribbon tab (Table, Picture, Header & Footer). */
function contextualTab(name: string, show: boolean, select = false) {
  const tab = $(`[data-tab="${name}"]`)
  if (tab.hidden !== show) return
  tab.hidden = !show
  if (show && select) showTab(name)
  if (!show && tab.classList.contains('active')) showTab('home')
}

/**
 * The table rows the selection touches: for each range (a cell selection has one
 * per cell), the rows between its two ends in the innermost table holding both.
 */
function selectedRows(): { pos: number; node: PMNode }[] {
  const { state } = ed()
  const found = new Map<number, PMNode>()
  for (const { $from, $to } of state.selection.ranges) {
    for (let d = $from.depth; d > 0; d--) {
      if ($from.node(d).type.name !== 'tableRow') continue
      const t = d - 1
      if ($to.depth <= t || $to.node(t) !== $from.node(t)) continue // the other end is outside this table
      const table = $from.node(t)
      const start = $from.start(t)
      const last = Math.max($from.index(t), $to.index(t))
      let pos = start
      table.forEach((row, _off, i) => {
        if (i >= Math.min($from.index(t), $to.index(t)) && i <= last) found.set(pos, row)
        pos += row.nodeSize
      })
      break
    }
  }
  return [...found].sort((a, b) => a[0] - b[0]).map(([pos, node]) => ({ pos, node }))
}

/** Keep the selected rows on one page, or let them break across pages again. */
function toggleKeepRow() {
  const rows = selectedRows()
  if (!rows.length) return
  const keep = !rows[0].node.attrs.cantSplit
  const tr = ed().state.tr
  for (const r of rows) tr.setNodeMarkup(r.pos, undefined, { ...r.node.attrs, cantSplit: keep })
  ed().view.dispatch(tr)
  ed().commands.focus()
}

function updateUI() {
  uiFrame = 0
  $$('[data-active]').forEach((b) => b.classList.toggle('on', ed().isActive(b.dataset.active!)))
  const block = currentBlock()
  const align = block?.attrs.textAlign ?? 'left'
  $$('[data-align]').forEach((b) => b.classList.toggle('on', b.dataset.align === align))
  const style = block?.type.name === 'heading' ? `h${block.attrs.level}` : 'p'
  $$('[data-style]').forEach((b) => b.classList.toggle('on', b.dataset.style === style))

  const font = currentFont()
  if (![...fontSelect.options].some((o) => o.value === font)) {
    const o = new Option(font, font)
    o.style.fontFamily = `'${font}'`
    fontSelect.add(o)
  }
  if (document.activeElement !== fontSelect) fontSelect.value = font
  if (document.activeElement !== sizeInput) sizeInput.value = String(Math.round(currentFontSize() * 2) / 2)

  $$<HTMLButtonElement>('[data-cmd="undo"]').forEach((b) => (b.disabled = !ed().can().undo()))
  $$<HTMLButtonElement>('[data-cmd="redo"]').forEach((b) => (b.disabled = !ed().can().redo()))

  const inTable = ed().isActive('table')
  contextualTab('table', inTable)
  if (inTable) $('[data-cmd="keepRow"]').classList.toggle('on', !!selectedRows()[0]?.node.attrs.cantSplit)
  const picture = ed().isActive('image') || ed().isActive('textBox')
  contextualTab('picture', picture)
  if (picture) {
    const a = ed().getAttributes(floatType())
    $$('[data-wrap]').forEach((b) => b.classList.toggle('on', (a.wrap ?? 'inline') === b.dataset.wrap))
    $$('[data-img-align]').forEach((b) => b.classList.toggle('on', !!a.wrap && (a.align ?? 'left') === b.dataset.imgAlign))
  }
  contextualTab('hf', subKind === 'header' || subKind === 'footer', true)
  $('[data-cmd="titlePage"]').classList.toggle('on', sectionHF(editor.state.doc, hfSection()).titlePage)
  const hf = chrome.openHF()
  $('[data-cmd="linkPrev"]').classList.toggle('on', !!hf?.linked)
  $<HTMLButtonElement>('[data-cmd="linkPrev"]').disabled = !hf || hf.sec === 0
  $('[data-cmd="evenOdd"]').classList.toggle('on', !!editor.state.doc.attrs.evenOdd)
  $('[data-cmd="trackChanges"]').classList.toggle('on', review.tracking)
  $('#st-track').hidden = !review.tracking
  if (inTable) {
    $<HTMLButtonElement>('[data-cmd="mergeCells"]').disabled = !ed().can().mergeCells()
    $<HTMLButtonElement>('[data-cmd="splitCell"]').disabled = !ed().can().splitCell()
  }

  // Buttons the steps above turn on stay off for a Markdown file.
  if (app.format === 'md') $$<HTMLButtonElement>('[data-md-off]').forEach((b) => (b.disabled = true))
  updateStatus()
}

let wordTimer = 0
function updateStatus() {
  let page = 1
  try {
    const y = (editor.view.coordsAtPos(editor.state.selection.head).top - paper.getBoundingClientRect().top) / zoomScale()
    page = Math.min(app.pages, chrome.pageAt(y) + 1)
  } catch {
    /* view not ready */
  }
  $('#st-page').textContent = `Page ${page} of ${app.pages}`
  $('#st-page').hidden = app.pageless
  $$('[data-view]').forEach((b) => b.classList.toggle('on', (b.dataset.view === 'pageless') === app.pageless))
  clearTimeout(wordTimer)
  wordTimer = window.setTimeout(() => {
    const doc = editor.state.doc
    const { from, to, empty } = editor.state.selection
    const count = (t: string) => t.match(/[^\s\ufffc]+/g)?.length ?? 0
    const total = count(doc.textBetween(0, doc.content.size, ' ', ' '))
    $('#st-words').textContent = empty ? `${total.toLocaleString()} words` : `${count(doc.textBetween(from, to, ' ', ' ')).toLocaleString()} of ${total.toLocaleString()} words`
  }, 150)
}

// ================================================================ keyboard

window.addEventListener(
  'keydown',
  (e) => {
    const mod = e.ctrlKey || e.metaKey
    const k = e.key.toLowerCase()
    if (e.key === 'Escape') {
      if (!backdrop.hidden) return closeLinkDialog()
      if (openMenuEl) return closeMenus()
      if (!findbar.hidden) return closeFind()
      if (subEditor) return run(e, 'closeHF')
    }
    // Never let the web view reload and lose the document.
    if (e.key === 'F5' || (mod && k === 'r' && e.shiftKey)) return e.preventDefault()
    if (e.key === 'F12') return run(e, 'saveAs')
    if (!backdrop.hidden) return
    if (!mod) return
    if (e.altKey) {
      if (/^[1-4]$/.test(e.key)) return run(e, () => setStyle(`h${e.key}`))
      if (k === 'm') return run(e, 'newComment')
      if (k === 'f') return run(e, 'footnote')
      if (k === 'd') return run(e, 'endnote')
      return
    }
    if (e.shiftKey) {
      if (k === 's') return run(e, 'saveAs')
      if (k === 'e') return run(e, 'trackChanges')
      if (k === 'n') return run(e, () => setStyle('p'))
      if (e.key === '>' || e.key === '.') return run(e, 'growFont')
      if (e.key === '<' || e.key === ',') return run(e, 'shrinkFont')
      if (e.key === '+' || e.key === '=') return run(e, 'superscript')
      return
    }
    const map: Record<string, string | (() => unknown)> = {
      n: 'new',
      o: 'open',
      s: 'save',
      p: 'print',
      f: 'find',
      h: 'replace',
      k: 'link',
      l: 'alignLeft',
      e: 'alignCenter',
      r: 'alignRight',
      j: 'alignJustify',
      ']': 'growFont',
      '[': 'shrinkFont',
      '=': 'subscript',
      ' ': () => ed().chain().focus().unsetAllMarks().run(),
      '1': () => ed().chain().focus().setLineSpacing('1').run(),
      '2': () => ed().chain().focus().setLineSpacing('2').run(),
      '5': () => ed().chain().focus().setLineSpacing('1.5').run(),
      '-': 'zoomOut',
      g: () => {},
      u: 'underline',
      '`': 'code',
    }
    const action = map[k] ?? map[e.key]
    if (action !== undefined) return run(e, action)
  },
  true,
)

function run(e: KeyboardEvent, action: string | (() => unknown)) {
  e.preventDefault()
  e.stopPropagation()
  if (app.format === 'md' && typeof action === 'string' && MD_OFF.has(action)) return
  void (typeof action === 'string' ? commands[action]() : action())
}

/** Word's single line height depends on the font: measure the ones the styles use. */
function applyLineFactors() {
  const root = document.documentElement.style
  root.setProperty('--lf-doc', String(lineFactor(DEFAULT_FONT)))
  root.setProperty('--lf-heading', String(lineFactor('Calibri Light')))
  relayout()
}

// ================================================================ startup

createIcons({ icons })
applyLineFactors()
void document.fonts?.ready.then(() => {
  clearLineFactors()
  applyLineFactors()
})
void api.userName().then((name) => {
  if (name) Object.assign(me, { name, initials: initials(name) })
})
applyPage()
updateTitle()
scheduleUI()

void api.onCloseRequested(() => app.dirty, confirmDiscard)
void api.onFileDrop(async (paths) => {
  const doc = paths.find((p) => /\.(docx|md|markdown)$/i.test(p))
  if (doc) return openDocument(doc)
  for (const p of paths.filter((p) => /\.(png|jpe?g|gif|bmp|webp|svg)$/i.test(p))) {
    try {
      await insertImage(await api.readImagePath(p))
    } catch (e) {
      await api.showError(errorText(e))
    }
  }
})
void api.launchFile().then((p) => {
  if (p) void openDocument(p)
})

// Exposed for automated UI tests.
;(window as any).chaapa = { editor, app, loadDocument, applyPage, chrome, review, ed: () => ed(), renderMetafiles, save: () => saveDocument(false), saveAs: () => saveDocument(true), setView, setMarkdownMode, followRenamedPictures, syncNoteCopies }
