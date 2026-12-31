import { describe, expect, it, vi } from 'vitest';
import { formatChange, formatDuration } from './format';

vi.mock('@inertiajs/vue3', () => ({
    usePage: () => ({ props: { locale: 'en' } }),
}));

describe('duration labels', () => {
    it('carries rounded seconds across minute and hour boundaries', () => {
        expect(formatDuration(59.6)).toBe(formatDuration(60));
        expect(formatDuration(119.5)).toBe(formatDuration(120));
        expect(formatDuration(3599.9)).toBe(formatDuration(3600));
        expect(formatDuration(192)).toBe('3m 12s');
    });

    it('shows zero for invalid or negative durations', () => {
        for (const seconds of [NaN, Infinity, -5]) {
            expect(formatDuration(seconds)).toBe(formatDuration(0));
        }
    });
});

it('rounds equal gains and losses symmetrically', () => {
    expect(formatChange(1.5)).toBe('+2%');
    expect(formatChange(-1.5)).toBe('-2%');
    expect(formatChange(-0.1)).toBe('0%');
});
