import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { useJson } from '@/shared/composables/useJson';

vi.mock('vue', async (importOriginal) => ({
    ...(await importOriginal<typeof import('vue')>()),
    onBeforeUnmount: () => {},
}));

let answers: Record<string, (response: unknown) => void>;
const ok = (value: unknown) => ({ ok: true, json: async () => value });

beforeEach(() => {
    answers = {};
    vi.stubGlobal(
        'fetch',
        (url: string) =>
            new Promise((resolve) => {
                answers[url] = resolve;
            }),
    );
});
afterEach(() => vi.unstubAllGlobals());

test('an older answer that arrives last is dropped', async () => {
    const { get, loading, failed } = useJson<string>();
    const city = get('/city');
    const country = get('/country');
    answers['/country'](ok('CA'));
    expect(await country).toBe('CA');
    answers['/city'](ok('Calgary'));
    expect(await city).toBeNull();
    expect([loading.value, failed.value]).toEqual([false, false]);
});

test('a failed read is told apart from an empty one', async () => {
    const { get, loading, failed } = useJson<string[]>();
    const broken = get('/broken');
    expect(loading.value).toBe(true);
    answers['/broken']({ ok: false, status: 500 });
    expect(await broken).toBeNull();
    expect([loading.value, failed.value]).toEqual([false, true]);
    const empty = get('/empty');
    answers['/empty'](ok([]));
    expect(await empty).toEqual([]);
    expect(failed.value).toBe(false);
});
