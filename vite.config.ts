import { fileURLToPath } from 'node:url';
import tailwindcss from '@tailwindcss/vite';
import vue from '@vitejs/plugin-vue';
import laravel from 'laravel-vite-plugin';
import { defineConfig } from 'vitest/config';

export default defineConfig({
    plugins: [
        laravel({ input: 'resources/js/app.ts', refresh: ['resources/views/**'], detectTls: false }),
        tailwindcss(),
        vue({ template: { transformAssetUrls: false } }),
    ],
    resolve: {
        alias: { '@': fileURLToPath(new URL('./resources/js', import.meta.url)) },
    },
    build: { sourcemap: false, chunkSizeWarningLimit: 900 },
    test: { include: ['resources/js/**/*.test.ts'] },
});
