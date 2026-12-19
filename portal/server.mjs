import http from 'node:http'
import { readFile } from 'node:fs/promises'
import { AdminClient, HelloVerifier, VanguardError, detectedReplica, replicaUrl } from '@midwess/vanguard-sdk'
import { VanguardListener } from '@midwess/vanguard-sdk/node'

const { version } = JSON.parse(await readFile(new URL('./package.json', import.meta.url)))
const development = process.argv.includes('--dev')
const host = process.env.HOST ?? '0.0.0.0'
const port = Number(process.env.FRONTEND_PORT ?? 4186)
const adminUrl = process.env.VANGUARD_ADMIN_URL ?? 'http://127.0.0.1:8081'
const admin = new AdminClient(adminUrl, process.env.VANGUARD_REPLICA_ID ?? 'compallm-portal-development')
const registration = await admin
  .register(
    'compallm-portal',
    version,
    {
      routes: [
        {
          name: 'web',
          path_prefix: '/',
          preserve_host: true,
          priority: -100,
          methods: ['GET', 'HEAD'],
          listeners: ['proxy'],
          replica_groups: [{ name: 'default', priority: 0 }],
        },
      ],
    },
    {
      ...(process.env.VANGUARD_REPLICA_URL ? replicaUrl(process.env.VANGUARD_REPLICA_URL) : detectedReplica(port, 'http')),
      groups: ['default'],
    },
  )
  .catch((error) => {
    if (!(error instanceof VanguardError) || error.kind !== 'transport') throw error
    console.error(`Cannot reach Vanguard admin at ${adminUrl}. Start the Vanguard Compose service.`)
    process.exit(1)
  })
if (registration.status !== 'current')
  throw new Error(`Vanguard did not activate Compallm Portal: ${registration.reason ?? registration.status}`)

const server = http.createServer()
let vite
const sockets = new Set()
try {
  if (development) {
    const { createServer } = await import('vite')
    vite = await createServer({ root: '.', server: { middlewareMode: true, hmr: { server, path: '/_vite-hmr' } } })
  }
  const handler = vite?.middlewares ?? (await import('./build/handler.js')).handler
  server.on('request', (request, response) => handler(request, response, () => response.writeHead(404).end()))
  const listener = new VanguardListener(new HelloVerifier(admin, registration), (socket) => {
    sockets.add(socket)
    socket.once('close', () => sockets.delete(socket))
    server.emit('connection', socket)
    socket.resume()
  })
  await listener.listen(port, host)
  console.log('Compallm Portal is registered at /.')
  const close = async () => {
    for (const socket of sockets) socket.destroy()
    await Promise.allSettled([listener.close(), vite?.close(), admin.deregister()])
  }
  process.once('SIGINT', close)
  process.once('SIGTERM', close)
} catch (error) {
  await Promise.allSettled([vite?.close(), admin.deregister()])
  throw error
}
