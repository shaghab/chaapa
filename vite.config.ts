import { defineConfig, type Plugin } from 'vite'
import { spawn } from 'node:child_process'
import { existsSync } from 'node:fs'
import { resolve } from 'node:path'

/**
 * Lets the UI run in a normal browser during development (`npm run dev`) by
 * passing .docx conversion to the Rust CLI. Not used by the desktop app.
 */
function devConverter(): Plugin {
  const exe = ['release', 'debug']
    .map((p) => resolve(__dirname, 'target', p, process.platform === 'win32' ? 'chaapa-cli.exe' : 'chaapa-cli'))
    .find(existsSync)
  const run = (args: string[], input: Buffer) =>
    new Promise<Buffer>((ok, fail) => {
      if (!exe) return fail(new Error('Build the converter first: cargo build -p chaapa-core'))
      const p = spawn(exe, args)
      const out: Buffer[] = []
      const err: Buffer[] = []
      p.stdout.on('data', (d) => out.push(d))
      p.stderr.on('data', (d) => err.push(d))
      p.on('error', fail)
      p.on('close', (code) => (code === 0 ? ok(Buffer.concat(out)) : fail(new Error(Buffer.concat(err).toString() || `exit ${code}`))))
      p.stdin.end(input)
    })
  return {
    name: 'chaapa-dev-converter',
    apply: 'serve',
    configureServer(server) {
      server.middlewares.use(async (req, res, next) => {
        const route = req.url === '/__dev/import' ? 'import' : req.url === '/__dev/export' ? 'export' : null
        if (!route || req.method !== 'POST') return next()
        const chunks: Buffer[] = []
        for await (const c of req) chunks.push(c as Buffer)
        try {
          const out = await run(route === 'import' ? ['import', '-'] : ['export', '-', '-'], Buffer.concat(chunks))
          res.setHeader('content-type', route === 'import' ? 'application/json' : 'application/octet-stream')
          res.end(out)
        } catch (e) {
          res.statusCode = 500
          res.end(String((e as Error).message))
        }
      })
    },
  }
}

export default defineConfig({
  plugins: [devConverter()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ['**/src-tauri/**', '**/core/**', '**/target/**'] } },
  build: { target: 'chrome105', outDir: 'dist', emptyOutDir: true, chunkSizeWarningLimit: 2000 },
})
