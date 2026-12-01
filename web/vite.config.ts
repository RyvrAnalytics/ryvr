import { fileURLToPath } from 'node:url';
import tailwindcss from '@tailwindcss/vite';
import vue from '@vitejs/plugin-vue';
import { defineConfig } from 'vitest/config';

export default defineConfig({
    plugins: [tailwindcss(), vue({ template: { transformAssetUrls: false } })],
    resolve: {
        alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) },
    },
    build: {
        manifest: true,
        emptyOutDir: true,
        // Go embeds dist, so the build stays readable in size: no source maps.
        sourcemap: false,
        chunkSizeWarningLimit: 900,
        rollupOptions: { input: 'src/app.ts' },
    },
    test: { include: ['src/**/*.test.ts'] },
});
