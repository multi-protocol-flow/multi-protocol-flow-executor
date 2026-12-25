import { defineConfig } from 'vitest/config'
import react from '@vitejs/plugin-react'
import path from 'path'

export default defineConfig({
  plugins: [react()],
  optimizeDeps: {
    // 限制 dep-scan 范围，避免扫到 src-tauri/target/ 下数万 Rust 产物触发 EMFILE
    entries: ['src/**/*.{ts,tsx,mts,cts}'],
  },
  server: {
    watch: {
      ignored: [
        '**/src-tauri/target/**',
        '**/plugins/**/target/**',
        '**/plugins/**/node_modules/**',
        '**/plugins/**/dist*/**',
        '**/.git/**',
        '**/node_modules/**',
        '**/website/**',
        '**/echo/**',
        '**/**.mpf',
      ],
    },
  },
  test: {
    environment: 'jsdom',
    globals: true,
    setupFiles: ['./src/__tests__/setup.ts'],
    // 全量并发跑在低速机器上单测常超 5s 默认值；20s 提供余量且仍能暴露真实挂起
    testTimeout: 20000,
    coverage: {
      provider: 'v8',
      reporter: ['text', 'json', 'html'],
      include: ['src/**/*.{ts,tsx}'],
      exclude: ['src/__tests__/**', 'src/test-utils/**'],
      thresholds: {
        statements: 80,
        branches: 75,
        functions: 80,
        lines: 80,
      },
    },
  },
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './src'),
    },
  },
})
