<script setup lang="ts">
import { Link } from '@inertiajs/vue3';
import DimensionIcon from '@/domains/reporting/components/DimensionIcon.vue';
import SiteIcon from '@/shared/components/SiteIcon.vue';
import {
    channelLabel,
    countryName,
    formatChange,
    formatExact,
    formatNumber,
} from '@/domains/reporting/format';
import { formatDate, formatNumberWith, plural, t } from '@/shared/i18n';

export type Finding = {
    kind: 'rising' | 'falling' | 'new' | 'spike' | 'silent';
    dimension?: string | null;
    value?: string | null;
    site?: { id: string; name: string; domain?: string };
    current: number;
    previous: number;
    change: number | null;
    metric: string;
};

defineProps<{
    findings: Finding[];
    siteHref?: (id: string) => string;
    emptyText?: string;
}>();
const emit = defineEmits<{ filter: [dimension: string, value: string] }>();

const FILTERABLE = [
    'referrer',
    'page',
    'channel',
    'utm_campaign',
    'country',
    'event',
];

/** "12 visitors", "12 views" or "12 times", for the finding's metric. */
function amount(f: Finding, value: number, format = formatExact): string {
    const count = format(value);
    if (f.metric === 'pageviews')
        return plural(value, ':count view', ':count views', { count });
    if (f.metric === 'events')
        return plural(value, ':count time', ':count times', { count });
    return plural(value, ':count visitor', ':count visitors', { count });
}

function visitors(value: number): string {
    return plural(value, ':count visitor', ':count visitors', {
        count: formatExact(value),
    });
}

function subject(f: Finding): string {
    if (f.site) return f.site.name;
    if (!f.dimension) return t('Visitors');
    if (f.dimension === 'country') return countryName(f.value ?? '');
    if (f.dimension === 'utm_campaign')
        return t('Campaign :name', { name: f.value ?? '' });
    if (f.dimension === 'channel')
        return t(':channel traffic', { channel: channelLabel(f.value ?? '') });
    if (f.dimension === 'event')
        return t('“:name” events', { name: f.value ?? '' });
    return f.value ?? '';
}

function badge(f: Finding): string {
    if (f.kind === 'new') return `+${formatNumber(f.current)}`;
    if (f.kind === 'silent') return t('Quiet');
    if (f.kind === 'spike')
        return `${formatNumberWith(f.current / Math.max(1, f.previous), {
            minimumFractionDigits: 1,
            maximumFractionDigits: 1,
        })}×`;
    return formatChange(f.change ?? 0);
}

function sentence(f: Finding): string {
    if (f.kind === 'silent')
        return t(
            'had :visitors last period and none now. Check that its tracking code is still installed.',
            { visitors: visitors(f.previous) },
        );
    if (f.kind === 'spike')
        return t(
            'was the busiest day, with :visitors against a typical :typical.',
            { visitors: visitors(f.current), typical: formatExact(f.previous) },
        );
    if (f.kind === 'new') {
        if (f.dimension === 'referrer')
            return t(
                'sent :visitors, compared with 0 in the previous period.',
                { visitors: visitors(f.current) },
            );
        if (f.dimension === 'event')
            return t(
                'were recorded :times, compared with 0 in the previous period.',
                { times: amount(f, f.current) },
            );
        return t('had :amount, compared with 0 in the previous period.', {
            amount: amount(f, f.current),
        });
    }
    const rising = f.kind === 'rising';
    if (f.dimension === 'referrer') {
        const replace = {
            visitors: visitors(f.current),
            previous: formatExact(f.previous),
        };
        return rising
            ? t('sent :visitors, up from :previous.', replace)
            : t('sent :visitors, down from :previous.', replace);
    }
    const replace = {
        amount: amount(f, f.current, formatNumber),
        previous: formatNumber(f.previous),
    };
    return rising
        ? t('up to :amount, from :previous.', replace)
        : t('down to :amount, from :previous.', replace);
}

function moreThanBefore(f: Finding): string {
    const count = formatExact(f.current);
    if (f.metric === 'events')
        return plural(
            f.current,
            ':count more event than in the previous period',
            ':count more events than in the previous period',
            { count },
        );
    if (f.metric === 'pageviews')
        return plural(
            f.current,
            ':count more view than in the previous period',
            ':count more views than in the previous period',
            { count },
        );
    return plural(
        f.current,
        ':count more visitor than in the previous period',
        ':count more visitors than in the previous period',
        { count },
    );
}

function tone(f: Finding): string {
    if (f.kind === 'new') return 'text-river';
    if (f.kind === 'falling' || f.kind === 'silent') return 'text-down';
    return 'text-up';
}

function spikeDay(value: string | null | undefined): string {
    if (!value) return '';
    const [y, m, d] = value.split('-').map(Number);
    return formatDate(Date.UTC(y, m - 1, d), {
        weekday: 'long',
        month: 'short',
        day: 'numeric',
        timeZone: 'UTC',
    });
}
</script>

<template>
    <section class="panel flex flex-col" aria-labelledby="what-changed">
        <h2 id="what-changed" class="text-sm text-muted-foreground">
            {{ t('What changed') }}
        </h2>
        <ol v-if="findings.length" class="mt-3 flex-1 divide-y divide-border">
            <li
                v-for="(f, i) in findings"
                :key="i"
                class="grid grid-cols-[3.5rem_1fr] gap-3 py-3 first:pt-1"
            >
                <span
                    class="text-right text-lg leading-6 font-light"
                    :class="tone(f)"
                    :title="f.kind === 'new' ? moreThanBefore(f) : undefined"
                    >{{ badge(f) }}</span
                >
                <p class="text-sm leading-6">
                    <SiteIcon
                        v-if="f.site && f.site.domain"
                        :domain="f.site.domain"
                        :size="14"
                        class="mr-1.5 inline-block align-[-2px]"
                    />
                    <DimensionIcon
                        v-else-if="
                            f.dimension &&
                            f.value &&
                            ['referrer', 'country', 'channel'].includes(
                                f.dimension,
                            )
                        "
                        :dimension="f.dimension"
                        :value="f.value"
                        class="mr-1.5 inline-block align-[-2px]"
                    />
                    <Link
                        v-if="f.site && siteHref"
                        :href="siteHref(f.site.id)"
                        class="font-medium hover:underline hover:underline-offset-4"
                        >{{ subject(f) }}</Link
                    >
                    <button
                        v-else-if="
                            f.dimension &&
                            f.value &&
                            FILTERABLE.includes(f.dimension)
                        "
                        type="button"
                        class="text-left font-medium break-all hover:underline hover:underline-offset-4"
                        :title="t('Show only :value', { value: subject(f) })"
                        @click="emit('filter', f.dimension, f.value)"
                    >
                        {{ subject(f) }}
                    </button>
                    <span v-else-if="f.kind === 'spike'" class="font-medium">{{
                        spikeDay(f.value)
                    }}</span>
                    <span v-else class="font-medium">{{ subject(f) }}</span>
                    {{ ' '
                    }}<span class="text-muted-foreground">{{
                        sentence(f)
                    }}</span>
                </p>
            </li>
        </ol>
        <p v-else class="mt-3 text-sm text-muted-foreground">
            {{
                emptyText ??
                t(
                    'Nothing out of the ordinary compared with the previous period.',
                )
            }}
        </p>
    </section>
</template>
