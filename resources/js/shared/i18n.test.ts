import { expect, it, vi } from 'vitest';
import { t } from './i18n';
import { channelLabel } from '@/domains/reporting/format';
import { dimensionLabel } from '@/domains/reporting/useAnalyticsQuery';

vi.mock('@inertiajs/vue3', () => ({
    usePage: () => ({ props: { strings: { Page: 'Seite' } } }),
}));

it('keeps unknown keys and missing placeholder names as literal text', () => {
    for (const name of ['toString', 'constructor', '__proto__']) {
        expect(t(name)).toBe(name);
        expect(t(':' + name)).toBe(':' + name);
        expect(channelLabel(name)).toBe(name);
        expect(dimensionLabel(name)).toBe(name);
    }
    expect(dimensionLabel('page')).toBe('Seite');
    expect(t(':count visits', { count: 2 })).toBe('2 visits');
});
