import adapter from '@sveltejs/adapter-node'
import { vitePreprocess } from '@sveltejs/vite-plugin-svelte'
import graphql from '@compallm/contract/houdini/vite'
import { type Connect, defineConfig, loadEnv } from 'vite'
import { sveltekit } from '@sveltejs/kit/vite'
import tailwindcss from '@tailwindcss/vite'
import compression from 'compression'
import { constants } from 'node:zlib'
export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, process.cwd(), '')
  return {
    plugins: [
      {
        name: 'portal-asset-compression',
        configureServer(server) {
          const compressAssets = compression({
            level: constants.Z_BEST_SPEED,
            brotli: { params: { [constants.BROTLI_PARAM_QUALITY]: 1 } },
            filter(request, response) {
              const path = request.url?.split('?', 1)[0]
              if (path === '/api' || path?.startsWith('/api/') || response.statusCode === 206) return false
              const type = response.getHeader('Content-Type')
              return (
                typeof type === 'string' &&
                /^(?:text\/(?:javascript|css)|application\/(?:javascript|wasm)|image\/svg\+xml)(?:;|$)/i.test(type) &&
                compression.filter(request, response)
              )
            },
          })
          server.middlewares.use(compressAssets as Connect.NextHandleFunction)
        },
      },
      graphql(),
      tailwindcss(),
      sveltekit({
        preprocess: vitePreprocess(),
        compilerOptions: { experimental: { async: true } },
        experimental: { forkPreloads: true },
        serviceWorker: { register: false },
        adapter: adapter({ out: 'build', precompress: true }),
      }),
    ],
    resolve: { dedupe: ['svelte'] },
    optimizeDeps: { exclude: ['@cedar-policy/cedar-wasm'] },
    server: {
      port: Number(env.FRONTEND_PORT || 4186),
      strictPort: true,
      allowedHosts: ['host.lima.internal'],
      proxy: { '/api': { target: env.RUST_API_ORIGIN || 'http://127.0.0.1:3000' } },
      fs: { allow: ['..'] },
    },
    cacheDir: 'node_modules/.vite-svelte-portal',
  }
})
