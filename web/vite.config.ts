// Vite + Vuetify setup (as in sol-explorer's frontend). In development `/api` goes to a local
// `filltax api` (API_LISTEN, 127.0.0.1:8095 by default).
import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import vuetify from 'vite-plugin-vuetify'
import * as path from 'path'

export default defineConfig({
  plugins: [vue(), vuetify({ autoImport: true })],
  server: {
    proxy: {
      '/api': process.env.FILLTAX_API ?? 'http://127.0.0.1:8095',
    },
  },
  resolve: {
    alias: {
      '@': path.resolve(__dirname, 'src'),
    },
  },
})
