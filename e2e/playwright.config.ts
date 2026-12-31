import { defineConfig } from '@playwright/test';

// Browser tests and the README screenshots. See CONTRIBUTING.md.
export default defineConfig({
    testDir: '.',
    testMatch: '*.spec.ts',
    fullyParallel: false,
    workers: 1,
    timeout: 120_000,
    reporter: 'list',
    use: {
        baseURL: process.env.APP_URL ?? 'http://localhost:18090',
        viewport: { width: 1440, height: 900 },
        deviceScaleFactor: 2,
        // Shows what the page waited for when a test fails.
        trace: 'retain-on-failure',
        // The test site is public to Chrome, and RYVR is on this machine.
        launchOptions: {
            args: ['--disable-features=LocalNetworkAccessChecks'],
        },
    },
});
