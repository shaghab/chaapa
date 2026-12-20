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

export interface Opened {
  path: string | null
  name: string
  doc: any
  page: PageSetup
  view?: View
}

export type View = 'print' | 'pageless'

export interface Saved {
  path: string | null
  name: string
}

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
  const res = await fetch('/__dev/import', { method: 'POST', body: file })
  if (!res.ok) throw new Error(await res.text())
  const r = await res.json()
  return { path: null, name: name.replace(/\.docx$/i, ''), doc: r.doc, page: r.page, view: r.view }
}

export async function openDialog(): Promise<Opened | null> {
  if (isDesktop) return invoke<Opened | null>('open_dialog')
  const file = await pickFile('.docx,application/vnd.openxmlformats-officedocument.wordprocessingml.document')
  return file ? devImport(file, file.name) : null
}

export async function openPath(path: string): Promise<Opened> {
  return invoke<Opened>('open_path', { path })
}

export async function launchFile(): Promise<string | null> {
  return isDesktop ? invoke<string | null>('launch_file') : null
}

export async function save(path: string | null, suggestedName: string, payload: { doc: any; page: PageSetup; view?: View }): Promise<Saved | null> {
  if (isDesktop) {
    const r = await invoke<[string, string] | null>('save', { path, suggestedName, payload })
    return r ? { path: r[0], name: r[1] } : null
  }
  const res = await fetch('/__dev/export', { method: 'POST', body: JSON.stringify(payload), headers: { 'content-type': 'application/json' } })
  if (!res.ok) throw new Error(await res.text())
  const blob = await res.blob()
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = `${suggestedName}.docx`
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 10_000)
  return { path: null, name: suggestedName }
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
