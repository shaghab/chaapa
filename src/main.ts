import './style.css'
import { Editor } from '@tiptap/core'
import { EditorState, TextSelection } from '@tiptap/pm/state'
import StarterKit from '@tiptap/starter-kit'
import { TextStyle, Color, FontFamily, FontSize } from '@tiptap/extension-text-style'
import Highlight from '@tiptap/extension-highlight'
import TextAlign from '@tiptap/extension-text-align'
import Subscript from '@tiptap/extension-subscript'
import Superscript from '@tiptap/extension-superscript'
import Image from '@tiptap/extension-image'
import { Table, TableRow, TableHeader } from '@tiptap/extension-table'
import { createIcons, icons } from './icons'
import * as api from './api'
import type { PageSetup } from './api'
import { ParagraphFormat, PageBreak, ShadedTableCell, Search, searchKey, createPagination, PAGE_GAP, type SearchState } from './extensions'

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

const pagination = createPagination(
  () => ({ height: px(app.page.height), marginTop: px(app.page.marginTop), marginBottom: px(app.page.marginBottom) }),
  () => paper.getBoundingClientRect().width / px(app.page.width) || 1,
  ({ pages }) => {
    app.pages = pages
    paper.style.minHeight = `${pages * px(app.page.height) + (pages - 1) * PAGE_GAP}px`
    scheduleUI()
  },
)

const editor = new Editor({
  element: $('#editor'),
  extensions: [
    StarterKit.configure({
      code: false,
      codeBlock: false,
      blockquote: false,
      heading: { levels: [1, 2, 3, 4, 5, 6] },
      link: { openOnClick: false, autolink: true, defaultProtocol: 'https' },
    }),
    TextStyle,
    Color,
    FontFamily,
    FontSize,
    Highlight.configure({ multicolor: true }),
    TextAlign.configure({ types: ['heading', 'paragraph'], alignments: ['left', 'center', 'right', 'justify'] }),
    Subscript,
    Superscript,
    Image.configure({
      inline: true,
      allowBase64: true,
      resize: { enabled: true, directions: ['top-left', 'top-right', 'bottom-left', 'bottom-right'], minWidth: 16, minHeight: 16, alwaysPreserveAspectRatio: true },
    }),
    Table.configure({ resizable: true, cellMinWidth: 24 }),
    TableRow,
    TableHeader,
    ShadedTableCell,
    ParagraphFormat,
    PageBreak,
    Search,
    pagination,
  ],
  content: '<p></p>',
  autofocus: 'start',
  editorProps: {
    attributes: { spellcheck: 'true', 'aria-label': 'Document' },
    handlePaste: (_view, event) => insertImageFiles(event.clipboardData?.files),
    handleDrop: (_view, event) => insertImageFiles((event as DragEvent).dataTransfer?.files),
    handleClick: (_view, _pos, event) => {
      const a = (event.target as HTMLElement).closest('a')
      if (a && (event.ctrlKey || event.metaKey)) {
        void api.openUrl(a.getAttribute('href') || '')
        return true
      }
      return false
    },
  },
  onUpdate: () => markDirty(),
  onTransaction: () => scheduleUI(),
})

function insertImageFiles(files?: FileList | null) {
  const images = Array.from(files ?? []).filter((f) => f.type.startsWith('image/'))
  if (!images.length) return false
  images.forEach(async (f) => insertImage(await api.readAsDataUrl(f)))
  return true
}

async function insertImage(src: string) {
  const size = await imageSize(src).catch(() => null)
  const maxW = px(app.page.width - app.page.marginLeft - app.page.marginRight)
  const attrs: Record<string, unknown> = { src }
  if (size) {
    const w = Math.min(size.w, maxW)
    attrs.width = Math.round(w)
    attrs.height = Math.round((size.h * w) / size.w)
  }
  editor.chain().focus().insertContent({ type: 'image', attrs }).run()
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
  editor.commands.setContent(doc, { emitUpdate: false })
  const state = EditorState.create({ doc: editor.state.doc, plugins: editor.state.plugins })
  editor.view.updateState(state)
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
    applyPage()
    loadDocument(opened.doc)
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
    showBusy(true)
    // Snapshot first: the user can keep typing while images convert and the file is written.
    const revision = app.revision
    const json = editor.getJSON()
    const page = { ...app.page }
    const doc = await normalizeImages(json)
    const saved = await api.save(saveAs ? null : app.path, app.name, { doc, page })
    if (!saved) return false
    app.path = saved.path ?? app.path
    app.name = saved.name
    // Only mark clean if nothing changed since the snapshot.
    if (app.revision === revision) app.dirty = false
    updateTitle()
    return true
  } catch (e) {
    await api.showError(`Could not save the document.\n\n${errorText(e)}`)
    return false
  } finally {
    showBusy(false)
  }
}

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e))
const showBusy = (on: boolean) => document.body.style.setProperty('cursor', on ? 'progress' : '')

/** Word can't read WebP/SVG/remote images: convert them to embedded PNGs. */
async function normalizeImages(node: any): Promise<any> {
  if (node.type === 'image') {
    const src: string = node.attrs?.src || ''
    if (/^data:image\/(png|jpe?g|gif|bmp);base64,/i.test(src)) return node
    try {
      const png = await toPng(src)
      return { ...node, attrs: { ...node.attrs, src: png } }
    } catch {
      return null
    }
  }
  if (Array.isArray(node.content)) {
    const kids = await Promise.all(node.content.map(normalizeImages))
    return { ...node, content: kids.filter(Boolean) }
  }
  return node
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

function applyPage() {
  const p = app.page
  const root = document.documentElement.style
  root.setProperty('--page-w', `${p.width}in`)
  root.setProperty('--m-top', `${p.marginTop}in`)
  root.setProperty('--m-right', `${p.marginRight}in`)
  root.setProperty('--m-bottom', `${p.marginBottom}in`)
  root.setProperty('--m-left', `${p.marginLeft}in`)
  $('#page-style').textContent = `@page { size: ${p.width}in ${p.height}in; margin: ${p.marginTop}in ${p.marginRight}in ${p.marginBottom}in ${p.marginLeft}in; }`
  relayout()
}

const relayout = () => window.dispatchEvent(new Event('chaapa:relayout'))

function setPage(change: Partial<PageSetup>) {
  app.page = { ...app.page, ...change }
  applyPage()
  markDirty()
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
  if (e.target === workspace || e.target === zoomBox || e.target === paper) {
    e.preventDefault()
    const below = e.target === paper ? e.clientY > paper.getBoundingClientRect().top + 40 : true
    editor.commands.focus(below ? 'end' : 'start')
  }
})

// ================================================================ text formatting helpers

function currentBlock() {
  const { $from } = editor.state.selection
  for (let d = $from.depth; d > 0; d--) {
    const n = $from.node(d)
    if (n.type.name === 'paragraph' || n.type.name === 'heading') return n
  }
  return null
}

function currentFontSize(): number {
  const s = editor.getAttributes('textStyle').fontSize as string | undefined
  if (s) return s.endsWith('px') ? parseFloat(s) * 0.75 : parseFloat(s)
  const b = currentBlock()
  return b?.type.name === 'heading' ? HEADING_SIZES[b.attrs.level] ?? 11 : 11
}

function currentFont(): string {
  const f = editor.getAttributes('textStyle').fontFamily as string | undefined
  if (f) return f.split(',')[0].replace(/["']/g, '').trim()
  return currentBlock()?.type.name === 'heading' ? 'Calibri Light' : DEFAULT_FONT
}

function setFontSize(pt: number) {
  if (!pt || pt < 1 || pt > 1638) return
  editor.chain().focus().setFontSize(`${pt}pt`).run()
}

function stepFont(dir: 1 | -1) {
  const cur = currentFontSize()
  const next = dir > 0 ? FONT_SIZES.find((s) => s > cur) ?? cur + 10 : [...FONT_SIZES].reverse().find((s) => s < cur) ?? Math.max(1, cur - 1)
  setFontSize(next)
}

function setStyle(style: string) {
  const c = editor.chain().focus()
  if (style === 'p') c.setParagraph().run()
  else c.setHeading({ level: Number(style.slice(1)) as 1 | 2 | 3 | 4 | 5 | 6 }).run()
}

function clearFormatting() {
  const c = editor.chain().focus().unsetAllMarks()
  if (currentBlock()?.type.name === 'heading') c.setParagraph()
  c.unsetTextAlign().setLineSpacing(null).setParagraphSpacing(null, null).run()
}

function setAlign(a: 'left' | 'center' | 'right' | 'justify') {
  editor.chain().focus().setTextAlign(a).run()
}

// ================================================================ commands

const commands: Record<string, () => unknown> = {
  new: newDocument,
  open: () => openDocument(),
  save: () => saveDocument(false),
  saveAs: () => saveDocument(true),
  print: () => window.print(),
  undo: () => editor.chain().focus().undo().run(),
  redo: () => editor.chain().focus().redo().run(),
  cut: () => {
    editor.commands.focus()
    document.execCommand('cut')
  },
  copy: () => {
    editor.commands.focus()
    document.execCommand('copy')
  },
  paste: async () => {
    editor.commands.focus()
    try {
      const items = await navigator.clipboard.read()
      for (const item of items) {
        const img = item.types.find((t) => t.startsWith('image/'))
        if (img) return insertImage(await api.readAsDataUrl(await item.getType(img)))
        if (item.types.includes('text/html')) return editor.commands.insertContent(await (await item.getType('text/html')).text())
        if (item.types.includes('text/plain')) {
          const text = await (await item.getType('text/plain')).text()
          return editor.commands.command(({ tr }) => (tr.insertText(text), true))
        }
      }
    } catch {
      await api.showError('Paste from the ribbon is blocked here. Use Ctrl+V instead.')
    }
  },
  bold: () => editor.chain().focus().toggleBold().run(),
  italic: () => editor.chain().focus().toggleItalic().run(),
  underline: () => editor.chain().focus().toggleUnderline().run(),
  strike: () => editor.chain().focus().toggleStrike().run(),
  subscript: () => editor.chain().focus().unsetSuperscript().toggleSubscript().run(),
  superscript: () => editor.chain().focus().unsetSubscript().toggleSuperscript().run(),
  growFont: () => stepFont(1),
  shrinkFont: () => stepFont(-1),
  clearFormat: clearFormatting,
  fontColor: () => editor.chain().focus().setColor(app.fontColor).run(),
  highlight: () => editor.chain().focus().toggleHighlight({ color: app.highlight }).run(),
  bulletList: () => editor.chain().focus().toggleBulletList().run(),
  orderedList: () => editor.chain().focus().toggleOrderedList().run(),
  indent: () => editor.chain().focus().indent().run(),
  outdent: () => editor.chain().focus().outdent().run(),
  alignLeft: () => setAlign('left'),
  alignCenter: () => setAlign('center'),
  alignRight: () => setAlign('right'),
  alignJustify: () => setAlign('justify'),
  find: () => openFind(false),
  replace: () => openFind(true),
  selectAll: () => editor.chain().focus().selectAll().run(),
  pageBreak: () => editor.chain().focus().setPageBreak().run(),
  image: async () => {
    const src = await api.pickImage()
    if (src) await insertImage(src)
  },
  link: openLinkDialog,
  hr: () => editor.chain().focus().setHorizontalRule().run(),
  date: () => {
    const text = new Date().toLocaleDateString(undefined, { year: 'numeric', month: 'long', day: 'numeric' })
    editor.chain().focus().command(({ tr }) => (tr.insertText(text), true)).run()
  },
  zoomIn: () => setZoom(app.zoom + 10),
  zoomOut: () => setZoom(app.zoom - 10),
  zoom100: () => setZoom(100),
  pageWidth: () => setZoom(((workspace.clientWidth - 48) / px(app.page.width)) * 100),
  rowAbove: () => editor.chain().focus().addRowBefore().run(),
  rowBelow: () => editor.chain().focus().addRowAfter().run(),
  colLeft: () => editor.chain().focus().addColumnBefore().run(),
  colRight: () => editor.chain().focus().addColumnAfter().run(),
  deleteRow: () => editor.chain().focus().deleteRow().run(),
  deleteCol: () => editor.chain().focus().deleteColumn().run(),
  deleteTable: () => editor.chain().focus().deleteTable().run(),
  mergeCells: () => editor.chain().focus().mergeCells().run(),
  splitCell: () => editor.chain().focus().splitCell().run(),
  headerRow: () => editor.chain().focus().toggleHeaderRow().run(),
}

// Ribbon buttons keep the editor's selection: act on click, never take focus.
document.addEventListener('mousedown', (e) => {
  const b = (e.target as HTMLElement).closest('button')
  if (b && !b.closest('.dialog') && !b.closest('#findbar')) e.preventDefault()
})
$$('[data-cmd]').forEach((b) => b.addEventListener('click', () => void commands[b.dataset.cmd!]?.()))
$$('[data-style]').forEach((b) => b.addEventListener('click', () => setStyle(b.dataset.style!)))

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
  editor.chain().focus().setFontFamily(fontSelect.value).run()
})
const sizeInput = $<HTMLInputElement>('#font-size')
$('#font-sizes').append(...FONT_SIZES.map((s) => new Option(String(s))))
sizeInput.addEventListener('change', () => setFontSize(parseFloat(sizeInput.value)))
sizeInput.addEventListener('keydown', (e) => {
  if (e.key === 'Enter') {
    setFontSize(parseFloat(sizeInput.value))
    editor.commands.focus()
  }
  if (e.key === 'Escape') editor.commands.focus()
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
    const p = app.page
    $$('#margins-menu [data-margins]').forEach((x) => {
      const [t, l, b, r] = x.dataset.margins!.split(',').map(Number)
      x.classList.toggle('on', t === p.marginTop && l === p.marginLeft && b === p.marginBottom && r === p.marginRight)
    })
  },
  'orientation-menu': () => {
    const land = app.page.width > app.page.height
    $$('#orientation-menu [data-orient]').forEach((x) => x.classList.toggle('on', (x.dataset.orient === 'landscape') === land))
  },
  'size-menu': () => {
    const [a, b] = [Math.min(app.page.width, app.page.height), Math.max(app.page.width, app.page.height)]
    $$('#size-menu [data-size]').forEach((x) => {
      const [w, h] = x.dataset.size!.split(',').map(Number)
      x.classList.toggle('on', Math.abs(w - a) < 0.02 && Math.abs(h - b) < 0.02)
    })
  },
}

$$('#spacing-menu [data-line]').forEach((b) =>
  b.addEventListener('click', () => {
    editor.chain().focus().setLineSpacing(b.dataset.line!).run()
    closeMenus()
  }),
)
$$('#spacing-menu [data-para-space]').forEach((b) =>
  b.addEventListener('click', () => {
    const blk = currentBlock()
    const before = blk?.attrs.spaceBefore ?? (blk?.type.name === 'heading' ? 12 : 0)
    const after = blk?.attrs.spaceAfter ?? 8
    if (b.dataset.paraSpace === 'before') editor.chain().focus().setParagraphSpacing(before > 0 ? 0 : 12, blk?.attrs.spaceAfter ?? null).run()
    else editor.chain().focus().setParagraphSpacing(blk?.attrs.spaceBefore ?? null, after > 0 ? 0 : 8).run()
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
    const { width, height } = app.page
    const land = b.dataset.orient === 'landscape'
    if (land !== width > height) setPage({ width: height, height: width })
    closeMenus()
  }),
)
$$('#size-menu [data-size]').forEach((b) =>
  b.addEventListener('click', () => {
    const [w, h] = b.dataset.size!.split(',').map(Number)
    const land = app.page.width > app.page.height
    setPage(land ? { width: h, height: w } : { width: w, height: h })
    closeMenus()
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
      editor.chain().focus().setColor(c).run()
    } else editor.chain().focus().unsetColor().run()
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
      editor.chain().focus().setHighlight({ color: c }).run()
    } else editor.chain().focus().unsetHighlight().run()
  },
})
buildPalette('shading-menu', {
  title: 'Theme Colors',
  colors: themeGrid(),
  standard: true,
  noneLabel: 'No Color',
  onPick: (c) => editor.chain().focus().setCellAttribute('backgroundColor', c).run(),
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
    editor.chain().focus().insertTable({ rows: +t.dataset.r!, cols: +t.dataset.c!, withHeaderRow: false }).run()
    closeMenus()
  })
}

// ================================================================ link dialog

const backdrop = $('#modal-backdrop')
const linkText = $<HTMLInputElement>('#link-text')
const linkUrl = $<HTMLInputElement>('#link-url')
let linkRange: { from: number; to: number } | null = null

function openLinkDialog() {
  if (editor.isActive('link')) editor.chain().extendMarkRange('link').run()
  const { from, to } = editor.state.selection
  linkRange = { from, to }
  linkText.value = editor.state.doc.textBetween(from, to, ' ')
  linkUrl.value = editor.getAttributes('link').href ?? ''
  $('#link-remove').hidden = !editor.isActive('link')
  backdrop.hidden = false
  ;(linkText.value ? linkUrl : linkText).focus()
}
function closeLinkDialog() {
  backdrop.hidden = true
  editor.commands.focus()
}
$('#link-dialog').addEventListener('submit', (e) => {
  e.preventDefault()
  let href = linkUrl.value.trim()
  if (!href || !linkRange) return closeLinkDialog()
  if (!/^[a-z][a-z0-9+.-]*:/i.test(href)) href = href.includes('@') && !href.includes('/') ? `mailto:${href}` : `https://${href}`
  const text = linkText.value || href
  const { from, to } = linkRange
  const current = editor.state.doc.textBetween(from, to, ' ')
  const c = editor.chain().focus().setTextSelection({ from, to })
  if (text !== current) c.insertContent({ type: 'text', text, marks: [{ type: 'link', attrs: { href } }] })
  else c.setLink({ href })
  c.run()
  closeLinkDialog()
})
$('#link-cancel').addEventListener('click', closeLinkDialog)
$('#link-remove').addEventListener('click', () => {
  editor.chain().focus().extendMarkRange('link').unsetLink().run()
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
  editor.commands.focus()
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

function updateUI() {
  uiFrame = 0
  $$('[data-active]').forEach((b) => b.classList.toggle('on', editor.isActive(b.dataset.active!)))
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

  $$<HTMLButtonElement>('[data-cmd="undo"]').forEach((b) => (b.disabled = !editor.can().undo()))
  $$<HTMLButtonElement>('[data-cmd="redo"]').forEach((b) => (b.disabled = !editor.can().redo()))

  const inTable = editor.isActive('table')
  const tableTab = $('[data-tab="table"]')
  if (tableTab.hidden === inTable) {
    tableTab.hidden = !inTable
    if (!inTable && tableTab.classList.contains('active')) showTab('home')
  }
  if (inTable) {
    $<HTMLButtonElement>('[data-cmd="mergeCells"]').disabled = !editor.can().mergeCells()
    $<HTMLButtonElement>('[data-cmd="splitCell"]').disabled = !editor.can().splitCell()
  }

  updateStatus()
}

let wordTimer = 0
function updateStatus() {
  const pitch = px(app.page.height) + PAGE_GAP
  let page = 1
  try {
    const scale = paper.getBoundingClientRect().width / px(app.page.width) || 1
    const y = (editor.view.coordsAtPos(editor.state.selection.head).top - paper.getBoundingClientRect().top) / scale
    page = Math.min(app.pages, Math.max(1, Math.floor(y / pitch) + 1))
  } catch {
    /* view not ready */
  }
  $('#st-page').textContent = `Page ${page} of ${app.pages}`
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
    }
    // Never let the web view reload and lose the document.
    if (e.key === 'F5' || (mod && k === 'r' && e.shiftKey)) return e.preventDefault()
    if (e.key === 'F12') return run(e, 'saveAs')
    if (!backdrop.hidden) return
    if (!mod) return
    if (e.altKey) {
      if (/^[1-4]$/.test(e.key)) return run(e, () => setStyle(`h${e.key}`))
      return
    }
    if (e.shiftKey) {
      if (k === 's') return run(e, 'saveAs')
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
      ' ': () => editor.chain().focus().unsetAllMarks().run(),
      '1': () => editor.chain().focus().setLineSpacing('1').run(),
      '2': () => editor.chain().focus().setLineSpacing('2').run(),
      '5': () => editor.chain().focus().setLineSpacing('1.5').run(),
      '-': 'zoomOut',
      g: () => {},
      u: 'underline',
    }
    const action = map[k] ?? map[e.key]
    if (action !== undefined) return run(e, action)
  },
  true,
)

function run(e: KeyboardEvent, action: string | (() => unknown)) {
  e.preventDefault()
  e.stopPropagation()
  void (typeof action === 'string' ? commands[action]() : action())
}

// ================================================================ startup

createIcons({ icons })
applyPage()
updateTitle()
scheduleUI()

void api.onCloseRequested(() => app.dirty, confirmDiscard)
void api.onFileDrop(async (paths) => {
  const docx = paths.find((p) => /\.docx$/i.test(p))
  if (docx) return openDocument(docx)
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
;(window as any).chaapa = { editor, app, loadDocument, applyPage }
