import {
    formatDate,
    formatNumberWith,
    locale,
    t,
    translatable,
} from '@/shared/i18n';

/** 1234 -> "1.2k" above ten thousand, full digits below. */
export function formatNumber(value: number): string {
    return Math.abs(value) >= 10000
        ? formatNumberWith(value, {
              notation: 'compact',
              maximumFractionDigits: 1,
          }).toLowerCase()
        : formatExact(value);
}

export function formatExact(value: number): string {
    return formatNumberWith(value, {});
}

function unit(value: number, unit: string): string {
    return formatNumberWith(value, {
        style: 'unit',
        unit,
        unitDisplay: 'narrow',
    });
}

/** Seconds -> "3m 12s", in the units of the active locale. */
export function formatDuration(seconds: number): string {
    const total = Number.isFinite(seconds)
        ? Math.max(0, Math.round(seconds))
        : 0;
    const h = Math.floor(total / 3600);
    const m = Math.floor((total % 3600) / 60);
    const s = total % 60;
    if (h) return `${unit(h, 'hour')} ${unit(m, 'minute')}`;
    if (m) return `${unit(m, 'minute')} ${unit(s, 'second')}`;
    return unit(s, 'second');
}

export function formatPercent(value: number, digits = 1): string {
    return formatNumberWith(value / 100, {
        style: 'percent',
        maximumFractionDigits: digits,
    });
}

/** Relative change in percent, or null when there is nothing to compare with. */
export function change(current: number, previous: number): number | null {
    if (!previous) return current ? null : 0;
    return ((current - previous) / previous) * 100;
}

export function formatChange(value: number | null): string {
    if (value === null) return t('new');
    return formatNumberWith(value / 100, {
        style: 'percent',
        maximumFractionDigits: 0,
        signDisplay: 'exceptZero',
    });
}

export function countryName(code: string): string {
    if (!code) return t('Unknown');
    try {
        return (
            new Intl.DisplayNames([locale()], { type: 'region' }).of(code) ??
            code
        );
    } catch {
        return code;
    }
}

// The channels the server sorts sources into, and the bucket of the flow chart.
const NAMES: Record<string, string> = {
    Paid: translatable('Paid'),
    Email: translatable('Email'),
    'AI assistants': translatable('AI assistants'),
    Social: translatable('Social'),
    Search: translatable('Search'),
    Affiliate: translatable('Affiliate'),
    Referral: translatable('Referral'),
    Campaign: translatable('Campaign'),
    Direct: translatable('Direct'),
    Other: translatable('Other'),
    'Other pages': translatable('Other pages'),
};

/** A channel name in the active language. Other values stay as they are. */
export function channelLabel(value: string): string {
    return Object.hasOwn(NAMES, value) ? t(NAMES[value]) : value;
}

export function flag(code: string): string {
    if (!/^[A-Z]{2}$/.test(code)) return '';
    return String.fromCodePoint(
        0x1f1e6 + code.charCodeAt(0) - 65,
        0x1f1e6 + code.charCodeAt(1) - 65,
    );
}

function utcDay(bucket: string): Date {
    const [y, m, d] = bucket.slice(0, 10).split('-').map(Number);
    return new Date(Date.UTC(y, (m ?? 1) - 1, d ?? 1));
}

/** "2026-11-14" -> "Nov 14", "2026-11-14 09:00" -> "9 AM", "2026-11" -> "Nov 2026". */
export function bucketLabel(bucket: string, interval: string): string {
    if (interval === 'hour') {
        const hour = Number(bucket.slice(11, 13));
        return formatDate(Date.UTC(2000, 0, 1, hour), {
            hour: 'numeric',
            timeZone: 'UTC',
        });
    }
    return formatDate(
        utcDay(bucket),
        interval === 'month'
            ? { month: 'short', year: 'numeric', timeZone: 'UTC' }
            : { month: 'short', day: 'numeric', timeZone: 'UTC' },
    );
}

export function bucketTitle(bucket: string, interval: string): string {
    if (interval === 'hour') {
        const day = formatDate(utcDay(bucket), {
            weekday: 'short',
            month: 'short',
            day: 'numeric',
            timeZone: 'UTC',
        });
        return `${day}, ${bucketLabel(bucket, 'hour')}`;
    }
    if (interval === 'day') {
        return formatDate(utcDay(bucket), {
            weekday: 'short',
            month: 'short',
            day: 'numeric',
            year: 'numeric',
            timeZone: 'UTC',
        });
    }
    return bucketLabel(bucket, interval);
}

/** A custom period, such as "Nov 1, 2026 to Nov 14, 2026". */
export function rangeLabel(from: string, to: string): string {
    const day = (iso: string) =>
        formatDate(utcDay(iso), { dateStyle: 'medium', timeZone: 'UTC' });
    return t(':from to :to', { from: day(from), to: day(to) });
}
