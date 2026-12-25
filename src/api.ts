/**
 * Bridge to the Rust side. In the desktop app every call goes to a Tauri
 * command. In a plain browser (development only) the same Rust converter is
 * reached through the Vite dev server, and files go through the browser.
 */
import { invoke } from '@tauri-apps/api/core'

export const isDesktop = '__TAURI_INTERNALS__' in window

export interface PageSetup {
  width: number
  height: number
  marginTop: number
  marginRight: number
  marginBottom: number
  marginLeft: number
}

export type View = 'print' | 'pageless'
export type Format = 'docx' | 'md'

export interface Opened {
  path: string | null
  name: string
  doc: any
  page: PageSetup
  view?: View
  format?: Format
  /** A Markdown file as read: handed back on saving, so what wasn't changed keeps its text. */
  md?: any
}

export interface Saved {
  path: string | null
  name: string
  format: Format
  /** Markdown: the file as saved, read again (its document and its `md`). */
  /** For Markdown: the file as saved, read again, and the pictures whose address changed. */
  reread?: { doc: any; md: any; renamed?: Record<string, string> }
}

/** Where to save: a path (desktop) or, in a browser, just a name; the format follows its extension. */
export interface Target {
  path: string | null
  name: string
  format: Format
}

export const formatOf = (name: string): Format => (/\.(md|markdown)$/i.test(name) ? 'md' : 'docx')
const stem = (name: string) => name.replace(/\.(docx|md|markdown)$/i, '')

function pickFile(accept: string): Promise<File | null> {
  return new Promise((resolve) => {
    const input = document.createElement('input')
    input.type = 'file'
    input.accept = accept
    input.onchange = () => resolve(input.files?.[0] ?? null)
    input.addEventListener('cancel', () => resolve(null))
    input.click()
  })
}

async function devImport(file: Blob, name: string): Promise<Opened> {
  const format = formatOf(name)
  const res = await fetch(format === 'md' ? '/__dev/import?md' : '/__dev/import', { method: 'POST', body: file })
  if (!res.ok) throw new Error(await res.text())
  const r = await res.json()
  return { path: null, name: stem(name), doc: r.doc, page: r.page, view: r.view, format, md: r.md }
}

export async function openDialog(): Promise<Opened | null> {
  if (isDesktop) return invoke<Opened | null>('open_dialog')
  const file = await pickFile('.docx,.md,.markdown,application/vnd.openxmlformats-officedocument.wordprocessingml.document,text/markdown')
  return file ? devImport(file, file.name) : null
}

export async function openPath(path: string): Promise<Opened> {
  return invoke<Opened>('open_path', { path })
}

export async function launchFile(): Promise<string | null> {
  return isDesktop ? invoke<string | null>('launch_file') : null
}

/**
 * Where to save. With a path (Save) that is it; otherwise (Save As, or a new document)
 * asks, offering the document's own format first. Null if cancelled.
 */
export async function saveTarget(saveAs: boolean, path: string | null, name: string, format: Format): Promise<Target | null> {
  if (path && !saveAs) return { path, name, format: formatOf(path) }
  // In a browser there is no path: Save downloads it again under its name.
  if (!isDesktop && !saveAs) return { path: null, name, format }
  if (isDesktop) {
    const p = await invoke<string | null>('save_as_dialog', { suggestedName: name, format })
    return p ? { path: p, name: stem(p.split(/[\\/]/).pop() ?? p), format: formatOf(p) } : null
  }
  // In a browser the file is downloaded: its name's extension picks the format.
  const answer = prompt('Save as (.docx or .md)', `${stem(name)}.${format}`)
  return answer ? { path: null, name: stem(answer), format: formatOf(answer) } : null
}

export async function save(target: Target, payload: { doc: any; page: PageSetup; view?: View; md?: any }): Promise<Saved> {
  if (isDesktop) {
    const r = await invoke<[string, string, Format, any]>('save', { path: target.path, payload })
    return { path: r[0], name: r[1], format: r[2], reread: r[3] ?? undefined }
  }
  const md = target.format === 'md'
  const res = await fetch(md ? '/__dev/export?md' : '/__dev/export', { method: 'POST', body: JSON.stringify(payload), headers: { 'content-type': 'application/json' } })
  if (!res.ok) throw new Error(await res.text())
  const blob = await res.blob()
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = `${target.name}.${target.format}`
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 10_000)
  let reread: Saved['reread']
  if (md) {
    const r = await devImport(blob, `${target.name}.md`)
    reread = { doc: r.doc, md: r.md }
  }
  return { path: null, name: target.name, format: target.format, reread }
}

/** What Markdown can't keep of a document (fonts, colours, headers...). */
export async function markdownLosses(doc: any): Promise<string[]> {
  if (isDesktop) return invoke<string[]>('md_losses', { doc })
  const res = await fetch('/__dev/md-losses', { method: 'POST', body: JSON.stringify(doc), headers: { 'content-type': 'application/json' } })
  return res.ok ? res.json() : []
}

/** A yes/no question; `yes` names the button that goes ahead. */
export async function askToContinue(message: string, yes: string): Promise<boolean> {
  if (isDesktop) return invoke<boolean>('ask_continue', { message, yes })
  return confirm(message)
}

export async function askSaveChanges(name: string): Promise<'save' | 'discard' | 'cancel'> {
  if (isDesktop) return invoke('ask_save_changes', { name })
  return confirm(`Discard unsaved changes to "${name}"?`) ? 'discard' : 'cancel'
}

export async function showError(message: string) {
  if (isDesktop) await invoke('show_error', { message })
  else alert(message)
}

export async function setWindowTitle(title: string) {
  document.title = title
  if (isDesktop) {
    const { getCurrentWindow } = await import('@tauri-apps/api/window')
    await getCurrentWindow().setTitle(title)
  }
}

export async function pickImage(): Promise<string | null> {
  const file = await pickFile('image/png,image/jpeg,image/gif,image/bmp,image/webp,image/svg+xml')
  return file ? readAsDataUrl(file) : null
}

export function readAsDataUrl(file: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const r = new FileReader()
    r.onload = () => resolve(r.result as string)
    r.onerror = () => reject(r.error)
    r.readAsDataURL(file)
  })
}

/** Run `handler` when the user tries to close the window; return false to keep it open. */
export async function onCloseRequested(isDirty: () => boolean, handler: () => Promise<boolean>) {
  if (!isDesktop) {
    // Browsers only allow their own generic prompt here.
    window.addEventListener('beforeunload', (e) => {
      if (isDirty()) e.preventDefault()
    })
    return
  }
  const { getCurrentWindow } = await import('@tauri-apps/api/window')
  const win = getCurrentWindow()
  await win.onCloseRequested(async (event) => {
    if (!isDirty()) return
    event.preventDefault()
    if (await handler()) await win.destroy()
  })
}

/** Files dragged onto the window from Explorer. */
export async function onFileDrop(handler: (paths: string[]) => void) {
  if (!isDesktop) return
  const { getCurrentWebview } = await import('@tauri-apps/api/webview')
  await getCurrentWebview().onDragDropEvent((e) => {
    if (e.payload.type === 'drop') handler(e.payload.paths)
  })
}

export async function readImagePath(path: string): Promise<string> {
  return invoke<string>('read_image', { path })
}

/** Ctrl+Click on a link opens it in the default browser. */
export async function openUrl(url: string) {
  if (!/^(https?:|mailto:)/i.test(url)) return
  if (isDesktop) await invoke('open_url', { url })
  else window.open(url, '_blank', 'noopener')
}

/** The signed-in user's name, for comments and tracked changes. */
export async function userName(): Promise<string | null> {
  return isDesktop ? invoke<string | null>('user_name').catch(() => null) : null
}
