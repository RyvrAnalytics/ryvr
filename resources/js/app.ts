import { createInertiaApp } from '@inertiajs/vue3';
import type { DefineComponent } from 'vue';
import SettingsLayout from '@/domains/identity/layouts/SettingsLayout.vue';
import { initializeTheme } from '@/shared/composables/useAppearance';
import { initializeFlashToast } from '@/shared/flashToast';
import { plural, t } from '@/shared/i18n';
import AppLayout from '@/shared/layouts/AppLayout.vue';
import AuthLayout from '@/shared/layouts/AuthLayout.vue';
import './app.css';

// Each domain owns its pages: domains/<domain>/pages/<name>.vue answers to <name>.
const pages = import.meta.glob<{ default: DefineComponent }>(
    './domains/*/pages/**/*.vue',
);
const byName = Object.fromEntries(
    Object.entries(pages).map(([path, load]) => [
        path.replace(/^.*?\/pages\//, '').replace(/\.vue$/, ''),
        load,
    ]),
);

void createInertiaApp({
    title: (title) => (title ? `${title} - RYVR` : 'RYVR'),
    resolve: async (name) => {
        const load = byName[name];
        if (!load) throw new Error(`Unknown page ${name}`);
        return (await load()).default;
    },
    layout: (name) => {
        if (/^(auth|onboarding|invitations)\//.test(name)) return AuthLayout;
        if (name.startsWith('settings/')) return [AppLayout, SettingsLayout];
        return AppLayout;
    },
    withApp: (app) => {
        app.config.globalProperties.t = t;
        app.config.globalProperties.plural = plural;
        app.directive('focus', {
            mounted: (el: HTMLElement, shouldFocus) => {
                if (shouldFocus.value !== false) el.focus();
            },
        });
    },
    progress: { color: '#1d6a86' },
    // The Content-Security-Policy nonce, so the progress bar's <style> is allowed.
    nonce: document.querySelector<HTMLScriptElement>('script[nonce]')?.nonce,
});

initializeTheme();
initializeFlashToast();
