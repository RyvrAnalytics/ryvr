import { afterEach, beforeEach, expect, test, vi } from 'vitest';

type Hit = Record<string, unknown>;
let hits: Hit[];
let win: Record<string, any>;

function go(path: string) {
    win.history.pushState({}, '', path);
}

async function load(attributes: Record<string, string> = {}) {
    const location = new URL('https://example.com/a?utm_source=x');
    const all: Record<string, string> = {
        'data-key': 'ryvr_ingest_test',
        ...attributes,
    };
    const history = {
        pushState: (_: unknown, __: string, path: string) => {
            location.href = new URL(path, location.href).href;
        },
        replaceState: () => {},
    };
    win = {
        location,
        history,
        navigator: {},
        innerWidth: 1200,
        addEventListener: () => {},
    };
    vi.stubGlobal('window', win);
    vi.stubGlobal('document', {
        currentScript: {
            src: 'https://stats.example.com/r.js',
            getAttribute: (name: string) => all[name] ?? null,
        },
        referrer: '',
        readyState: 'complete',
        visibilityState: 'visible',
        addEventListener: () => {},
    });
    vi.stubGlobal('fetch', (_: string, init: { body: string }) => {
        hits.push(JSON.parse(init.body));
        return Promise.resolve();
    });
    vi.resetModules();
    await import('./index');
}

beforeEach(() => {
    hits = [];
    vi.useFakeTimers();
});
afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
});

test('nothing is sent after consent is declined', async () => {
    await load({ 'data-consent': 'required' });
    win.ryvr.consent(false);
    go('/b');
    win.ryvr.track('Signup');
    expect(hits).toEqual([]);
});

test('nothing more is sent after consent is withdrawn', async () => {
    await load({ 'data-consent': 'required' });
    win.ryvr.consent(true);
    expect(hits).toHaveLength(1);
    vi.advanceTimersByTime(5000);
    win.ryvr.consent(false);
    go('/b');
    expect(hits).toHaveLength(1);
});

test('held hits keep the page they happened on', async () => {
    await load({ 'data-consent': 'required' });
    go('/b');
    go('/c');
    expect(hits).toEqual([]);
    win.ryvr.consent(true);
    expect(hits.map((hit) => [hit.n, hit.u, hit.c])).toEqual([
        ['pageview', 'https://example.com/a?utm_source=x', 'granted'],
        ['pageview', 'https://example.com/b', 'granted'],
        ['pageview', 'https://example.com/c', 'granted'],
    ]);
});

test('time on a page counts for that page when the route changes', async () => {
    await load();
    vi.advanceTimersByTime(5000);
    go('/b');
    expect(hits.map((hit) => [hit.n, hit.u, hit.e])).toEqual([
        ['pageview', 'https://example.com/a?utm_source=x', undefined],
        ['engagement', 'https://example.com/a?utm_source=x', 5000],
        ['pageview', 'https://example.com/b', undefined],
    ]);
});
