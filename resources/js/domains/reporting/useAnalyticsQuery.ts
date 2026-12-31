import { router } from '@inertiajs/vue3';
import { t, translatable } from '@/shared/i18n';

export type QueryState = {
    period: string;
    from: string;
    to: string;
    filters: Record<string, string>;
    interval: string;
    timezone: string;
};

export const PERIODS: { value: string; label: string; short: string }[] = [
    {
        value: 'today',
        label: translatable('Today'),
        short: translatable('Today'),
    },
    {
        value: 'yesterday',
        label: translatable('Yesterday'),
        short: translatable('Yesterday'),
    },
    {
        value: '24h',
        label: translatable('Last 24 hours'),
        short: translatable('24h'),
    },
    {
        value: '7d',
        label: translatable('Last 7 days'),
        short: translatable('7d'),
    },
    {
        value: '30d',
        label: translatable('Last 30 days'),
        short: translatable('30d'),
    },
    {
        value: '90d',
        label: translatable('Last 90 days'),
        short: translatable('90d'),
    },
    {
        value: 'month',
        label: translatable('This month'),
        short: translatable('Month'),
    },
    {
        value: 'last_month',
        label: translatable('Last month'),
        short: translatable('Last month'),
    },
    {
        value: '12mo',
        label: translatable('Last 12 months'),
        short: translatable('12mo'),
    },
    {
        value: 'year',
        label: translatable('This year'),
        short: translatable('Year'),
    },
];

export const DIMENSION_LABELS: Record<string, string> = {
    page: translatable('Page'),
    entry_page: translatable('Entry page'),
    exit_page: translatable('Exit page'),
    hostname: translatable('Hostname'),
    referrer: translatable('Referrer'),
    channel: translatable('Channel'),
    utm_source: translatable('Source'),
    utm_medium: translatable('Medium'),
    utm_campaign: translatable('Campaign'),
    utm_content: translatable('Content'),
    utm_term: translatable('Term'),
    country: translatable('Country'),
    region: translatable('Region'),
    city: translatable('City'),
    browser: translatable('Browser'),
    os: translatable('OS'),
    device: translatable('Device'),
    language: translatable('Language'),
    event: translatable('Event'),
};

/** The name of a dimension in the active language. */
export function dimensionLabel(dimension: string): string {
    return Object.hasOwn(DIMENSION_LABELS, dimension)
        ? t(DIMENSION_LABELS[dimension])
        : dimension;
}

/** Query-string params for the current state, optionally changed. */
export function queryParams(
    state: QueryState,
    changes: Partial<{
        period: string;
        from: string;
        to: string;
        filters: Record<string, string>;
    }> = {},
): Record<string, string> {
    const period = changes.period ?? state.period;
    const filters = changes.filters ?? state.filters;
    const params: Record<string, string> = { period };

    if (period === 'custom') {
        params.from = changes.from ?? state.from;
        params.to = changes.to ?? state.to;
    }
    for (const [key, value] of Object.entries(filters)) {
        params[`f[${key}]`] = value;
    }

    return params;
}

export function useAnalyticsQuery(state: () => QueryState) {
    const visit = (changes: Parameters<typeof queryParams>[1]) => {
        router.get(window.location.pathname, queryParams(state(), changes), {
            preserveScroll: true,
            preserveState: true,
        });
    };

    return {
        setPeriod: (period: string, from?: string, to?: string) =>
            visit({ period, from, to }),
        addFilter: (dimension: string, value: string) => {
            // Entry and exit pages filter the page column.
            const key =
                dimension === 'entry_page' || dimension === 'exit_page'
                    ? 'page'
                    : dimension;
            visit({ filters: { ...state().filters, [key]: value } });
        },
        removeFilter: (dimension: string) => {
            const filters = { ...state().filters };
            delete filters[dimension];
            visit({ filters });
        },
        clearFilters: () => visit({ filters: {} }),
    };
}
