<script setup lang="ts">
import { Head, Link } from '@inertiajs/vue3';
import { X } from '@lucide/vue';
import { computed, ref } from 'vue';
import BreakdownPanel from '@/domains/reporting/components/BreakdownPanel.vue';
import type { BreakdownRow } from '@/domains/reporting/components/BreakdownPanel.vue';
import DimensionIcon from '@/domains/reporting/components/DimensionIcon.vue';
import EventsPanel from '@/domains/reporting/components/EventsPanel.vue';
import FirstVisit from '@/domains/reporting/components/FirstVisit.vue';
import type { Flows } from '@/domains/reporting/flows';
import PeriodPicker from '@/domains/reporting/components/PeriodPicker.vue';
import StreamChart from '@/domains/reporting/components/StreamChart.vue';
import type { SeriesPoint } from '@/domains/reporting/components/TrendChart.vue';
import WhatChanged from '@/domains/reporting/components/WhatChanged.vue';
import type { Finding } from '@/domains/reporting/components/WhatChanged.vue';
import { usePolling } from '@/shared/composables/usePolling';
import { formatDate, formatNumberWith, plural, t } from '@/shared/i18n';
import {
    dimensionLabel,
    PERIODS,
    queryParams,
    useAnalyticsQuery,
} from '@/domains/reporting/useAnalyticsQuery';
import type { QueryState } from '@/domains/reporting/useAnalyticsQuery';
import {
    periodIncludesNow,
    useDashboardRefresh,
} from '@/domains/reporting/useDashboardRefresh';
import {
    change,
    channelLabel,
    countryName,
    formatChange,
    formatDuration,
    formatExact,
    formatNumber,
    formatPercent,
    rangeLabel,
} from '@/domains/reporting/format';

type Summary = {
    visitors: number;
    visits: number;
    pageviews: number;
    bounce_rate: number;
    avg_duration: number;
    views_per_visit: number;
    events: number;
};

const props = defineProps<{
    site: {
        id: string;
        name: string;
        domain: string;
        timezone: string;
        canManage: boolean;
        canExport: boolean;
        canManageGoals: boolean;
    };
    query: QueryState;
    summary: Summary;
    previous: Summary;
    series: SeriesPoint[];
    channels: {
        name: string;
        visitors: number[];
        visits: number[];
        pageviews: number[];
    }[];
    panels: Record<string, BreakdownRow[]>;
    panelTabs: Record<string, string[]>;
    events: { value: string; visitors: number; events?: number }[];
    goals: {
        id: string;
        name: string;
        type: string;
        value: string;
        visitors: number;
        events: number;
        rate: number;
    }[];
    drops: Record<string, number>;
    live: number;
    currents: Finding[];
    flows: Flows;
    setup: { snippet: string | null } | null;
}>();

const { setPeriod, addFilter, removeFilter, clearFilters } = useAnalyticsQuery(
    () => props.query,
);
const { lastUpdated } = useDashboardRefresh(
    [
        'series',
        'channels',
        'summary',
        'previous',
        'panels',
        'events',
        'goals',
        'drops',
        'currents',
        'flows',
    ],
    () => !props.setup && periodIncludesNow(props.query),
);
const updatedTime = computed(() =>
    lastUpdated.value
        ? formatDate(lastUpdated.value, { hour: '2-digit', minute: '2-digit' })
        : '',
);

type ChartMetric = 'visitors' | 'visits' | 'pageviews';
const chartMetric = ref<ChartMetric>('visitors');
const channelLayers = computed(() =>
    props.channels.map((c) => ({
        name: channelLabel(c.name),
        values: c[chartMetric.value],
    })),
);
const buckets = computed(() => props.series.map((p) => p.bucket));
const chartTotals = computed(() =>
    props.series.map((p) => p[chartMetric.value]),
);
const chartGhost = computed(() =>
    props.series.map((p) => p.previous?.[chartMetric.value] ?? 0),
);

const LABELS = computed<Record<ChartMetric, string>>(() => ({
    visitors: t('Visitors'),
    visits: t('Visits'),
    pageviews: t('Pageviews'),
}));
const PANEL_TITLES = computed<Record<string, string>>(() => ({
    pages: t('Pages'),
    sources: t('Sources'),
    audience: t('Audience'),
}));

const lead = computed(() => ({
    value: props.summary[chartMetric.value],
    delta: change(
        props.summary[chartMetric.value],
        props.previous[chartMetric.value],
    ),
}));

const switchable = computed(() =>
    (Object.keys(LABELS.value) as ChartMetric[]).map((key) => ({
        key,
        label: LABELS.value[key],
        value: formatNumber(props.summary[key]),
        delta: change(props.summary[key], props.previous[key]),
    })),
);

const stats = computed(() => [
    {
        label: t('Bounce rate'),
        value: formatPercent(props.summary.bounce_rate, 0),
        delta: change(props.summary.bounce_rate, props.previous.bounce_rate),
        inverse: true,
    },
    {
        label: t('Visit duration'),
        value: formatDuration(props.summary.avg_duration),
        delta: change(props.summary.avg_duration, props.previous.avg_duration),
        inverse: false,
    },
    {
        label: t('Views per visit'),
        value: formatNumberWith(props.summary.views_per_visit, {
            minimumFractionDigits: 1,
            maximumFractionDigits: 1,
        }),
        delta: change(
            props.summary.views_per_visit,
            props.previous.views_per_visit,
        ),
        inverse: false,
    },
]);

const periodLabel = computed(() => {
    if (props.query.period === 'custom')
        return rangeLabel(props.query.from, props.query.to);
    const label = PERIODS.find((p) => p.value === props.query.period)?.label;
    return label ? t(label) : '';
});
const filters = computed(() => Object.entries(props.query.filters));
const hasData = computed(
    () => props.summary.visits > 0 || props.series.some((p) => p.pageviews > 0),
);

function dropLabel(reason: string, count: number): string {
    const shown = { count: formatExact(count) };
    switch (reason) {
        case 'bot':
            return plural(count, ':count crawler', ':count crawlers', shown);
        case 'ai_agent':
            return plural(count, ':count AI agent', ':count AI agents', shown);
        case 'monitor':
            return plural(
                count,
                ':count monitoring probe',
                ':count monitoring probes',
                shown,
            );
        case 'automation':
            return plural(
                count,
                ':count automated browser',
                ':count automated browsers',
                shown,
            );
        case 'rule':
            return plural(
                count,
                ':count hit excluded by your rules',
                ':count hits excluded by your rules',
                shown,
            );
        case 'hostname':
            return plural(
                count,
                ':count hit from another hostname',
                ':count hits from other hostnames',
                shown,
            );
        case 'referrer_spam':
            return plural(
                count,
                ':count referrer spam hit',
                ':count referrer spam hits',
                shown,
            );
        case 'shed':
            return plural(
                count,
                ':count hit refused while the server was overloaded',
                ':count hits refused while the server was overloaded',
                shown,
            );
        default:
            return `${formatExact(count)} ${reason}`;
    }
}
const dropList = computed(() =>
    Object.entries(props.drops).filter(([, n]) => n > 0),
);
const dropTotal = computed(() => dropList.value.reduce((a, [, n]) => a + n, 0));

function deltaClass(delta: number | null, inverse = false) {
    if (delta === null || Math.round(delta) === 0)
        return 'text-muted-foreground';
    return delta > 0 !== inverse ? 'text-up' : 'text-down';
}

function filterLabel(dimension: string, value: string) {
    const negate = value.startsWith('!');
    const raw = negate ? value.slice(1) : value;
    const shown =
        dimension === 'country'
            ? countryName(raw)
            : dimension === 'channel'
              ? channelLabel(raw)
              : raw || t('(none)');
    return {
        name: dimensionLabel(dimension),
        op: negate ? t('is not') : raw.includes('*') ? t('matches') : t('is'),
        value: shown,
    };
}

const exportHref = computed(
    () =>
        `/sites/${props.site.id}/export?${new URLSearchParams(queryParams(props.query))}`,
);

const live = ref(props.live);
usePolling<{ live: number }>(
    () => `/sites/${props.site.id}/realtime`,
    30_000,
    (answer) => (live.value = answer.live),
);
</script>

<template>
    <Head :title="site.name" />

    <header class="mb-6 flex flex-wrap items-end justify-between gap-4">
        <div class="min-w-0">
            <h1 class="truncate text-4xl font-light tracking-tight">
                {{ site.name }}
            </h1>
            <p
                class="mt-1 flex flex-wrap items-center gap-x-4 gap-y-1 text-sm text-muted-foreground"
            >
                <a
                    :href="`https://${site.domain}`"
                    target="_blank"
                    rel="noopener noreferrer"
                    class="hover:text-foreground"
                    >{{ site.domain }}</a
                >
                <Link
                    :href="`/sites/${site.id}/now`"
                    class="inline-flex items-center gap-1.5 hover:underline hover:underline-offset-4"
                    :class="live ? 'text-up' : 'hover:text-foreground'"
                    :title="t('See what visitors are doing right now')"
                >
                    <span
                        class="size-1.5 rounded-full"
                        :class="live ? 'bg-up' : 'bg-muted-foreground/40'"
                        aria-hidden="true"
                    />
                    {{ t(':count online now', { count: live }) }}
                </Link>
                <span v-if="updatedTime && !setup">
                    {{ t('Updated :time', { time: updatedTime }) }}
                </span>
            </p>
        </div>
        <div class="flex flex-wrap items-center gap-3">
            <PeriodPicker
                v-if="!setup"
                :period="query.period"
                :from="query.from"
                :to="query.to"
                @change="setPeriod"
            />
            <a
                v-if="site.canExport && !setup"
                :href="exportHref"
                class="text-sm text-muted-foreground hover:text-foreground"
                >{{ t('Export') }}</a
            >
            <Link
                :href="`/sites/${site.id}/settings`"
                class="text-sm text-muted-foreground hover:text-foreground"
                >{{ t('Settings') }}</Link
            >
        </div>
    </header>

    <FirstVisit
        v-if="setup"
        :site-id="site.id"
        :domain="site.domain"
        :snippet="setup.snippet"
    />

    <template v-else>
        <div
            v-if="filters.length"
            class="mb-4 flex flex-wrap items-center gap-2 text-sm"
        >
            <span class="text-muted-foreground">{{ t('Only') }}</span>
            <span
                v-for="[dimension, value] in filters"
                :key="dimension"
                class="inline-flex items-center gap-1.5 rounded-lg bg-card py-1 pr-1 pl-2.5"
            >
                <span class="text-muted-foreground"
                    >{{ filterLabel(dimension, value).name }}
                    {{ filterLabel(dimension, value).op }}</span
                >
                <span>{{ filterLabel(dimension, value).value }}</span>
                <button
                    type="button"
                    class="rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground"
                    :aria-label="
                        t('Remove :name filter', {
                            name: filterLabel(dimension, value).name,
                        })
                    "
                    @click="removeFilter(dimension)"
                >
                    <X class="size-3.5" />
                </button>
            </span>
            <button
                v-if="filters.length > 1"
                type="button"
                class="text-muted-foreground hover:text-foreground hover:underline hover:underline-offset-4"
                @click="clearFilters"
            >
                {{ t('Clear all') }}
            </button>
        </div>

        <div class="grid grid-cols-1 gap-4 lg:grid-cols-[minmax(0,1fr)_21rem]">
            <section class="panel" :aria-label="t('Traffic')">
                <div
                    class="flex flex-wrap items-start justify-between gap-x-10 gap-y-5"
                >
                    <div>
                        <p class="text-sm text-muted-foreground">
                            {{ LABELS[chartMetric] }} · {{ periodLabel }}
                        </p>
                        <p
                            class="mt-1 text-6xl leading-none font-light tracking-tight"
                            :title="formatExact(lead.value)"
                        >
                            {{ formatNumber(lead.value) }}
                        </p>
                        <p class="mt-2 text-sm" :class="deltaClass(lead.delta)">
                            {{ formatChange(lead.delta) }}
                            <span class="text-muted-foreground">{{
                                t('on the previous period')
                            }}</span>
                        </p>
                    </div>

                    <div
                        class="grid w-full max-w-md grid-cols-1 gap-x-8 text-sm min-[480px]:grid-cols-2 sm:w-auto"
                    >
                        <div class="space-y-0.5">
                            <button
                                v-for="m in switchable"
                                :key="m.key"
                                type="button"
                                class="flex w-full items-baseline gap-2 py-0.5 text-left"
                                :aria-pressed="chartMetric === m.key"
                                @click="chartMetric = m.key"
                            >
                                <span
                                    :class="
                                        chartMetric === m.key
                                            ? 'text-foreground underline decoration-river decoration-2 underline-offset-4'
                                            : 'text-muted-foreground hover:text-foreground'
                                    "
                                >
                                    {{ m.label }}
                                </span>
                                <span
                                    class="min-w-3 flex-1 translate-y-[-3px] border-b border-dotted border-muted-foreground/40"
                                    aria-hidden="true"
                                />
                                <span>{{ m.value }}</span>
                            </button>
                        </div>
                        <div class="space-y-0.5">
                            <div
                                v-for="s in stats"
                                :key="s.label"
                                class="flex items-baseline gap-2 py-0.5"
                            >
                                <span class="text-muted-foreground">{{
                                    s.label
                                }}</span>
                                <span
                                    class="min-w-3 flex-1 translate-y-[-3px] border-b border-dotted border-muted-foreground/40"
                                    aria-hidden="true"
                                />
                                <span
                                    :title="
                                        t(':change on the previous period', {
                                            change: formatChange(s.delta),
                                        })
                                    "
                                >
                                    {{ s.value }}
                                    <span
                                        class="ml-1 text-xs"
                                        :class="deltaClass(s.delta, s.inverse)"
                                        >{{
                                            s.delta === null
                                                ? ''
                                                : formatChange(s.delta)
                                        }}</span
                                    >
                                </span>
                            </div>
                        </div>
                    </div>
                </div>

                <div class="mt-6">
                    <StreamChart
                        v-if="hasData"
                        :layers="channelLayers"
                        :days="buckets"
                        :interval="query.interval as 'hour' | 'day' | 'month'"
                        :totals="chartTotals"
                        :ghost="chartGhost"
                        :total-label="LABELS[chartMetric]"
                        :other-label="
                            (count: number) =>
                                plural(
                                    count,
                                    ':count other channel',
                                    ':count other channels',
                                )
                        "
                        :describe="
                            t(':metric by channel', {
                                metric: LABELS[chartMetric],
                            })
                        "
                        :height="240"
                    />
                    <div
                        v-else
                        class="flex h-[240px] flex-col items-start justify-center gap-2 text-sm"
                    >
                        <p class="text-base">
                            {{ t('No visits in this period.') }}
                        </p>
                        <p class="text-muted-foreground">
                            {{
                                t(
                                    'If you just added this site, check that the tracking code is on your pages.',
                                )
                            }}
                            <Link
                                v-if="site.canManage"
                                :href="`/sites/${site.id}/settings`"
                                class="text-foreground underline underline-offset-4"
                                >{{ t('See the tracking code') }}</Link
                            >
                        </p>
                    </div>
                </div>
                <p class="mt-1 text-right text-xs text-muted-foreground">
                    {{ query.timezone }}
                </p>
            </section>

            <WhatChanged :findings="currents" @filter="addFilter" />
        </div>

        <section
            v-if="flows.links.length"
            class="panel mt-4"
            aria-labelledby="flow-title"
        >
            <div
                class="mb-5 flex flex-wrap items-baseline justify-between gap-2"
            >
                <h2 id="flow-title" class="text-sm text-muted-foreground">
                    {{ t('Where each channel lands') }}
                </h2>
                <span class="text-xs text-muted-foreground">{{
                    t("Share of each channel's visits by first page")
                }}</span>
            </div>
            <ul class="space-y-4">
                <li
                    v-for="source in flows.nodes.sources"
                    :key="source.name"
                    class="grid items-center gap-x-4 gap-y-1 sm:grid-cols-[9rem_1fr]"
                >
                    <button
                        type="button"
                        class="flex items-baseline justify-between gap-2 text-left text-sm hover:text-river disabled:cursor-default disabled:hover:text-current"
                        :disabled="source.name.startsWith('Other')"
                        @click="addFilter('channel', source.name)"
                    >
                        <span class="flex min-w-0 items-center gap-2">
                            <DimensionIcon
                                dimension="channel"
                                :value="source.name"
                            />
                            <span class="truncate">{{
                                channelLabel(source.name)
                            }}</span>
                        </span>
                        <span
                            class="text-xs text-muted-foreground tabular-nums"
                            >{{ formatNumber(source.visits) }}</span
                        >
                    </button>
                    <div
                        class="flex h-[26px] w-full overflow-hidden rounded-md"
                    >
                        <div
                            v-for="(page, pi) in flows.nodes.pages"
                            :key="page.name"
                            class="relative h-full min-w-0 border-r-2 border-card last:border-r-0"
                            :class="
                                [
                                    'bg-river',
                                    'bg-stream-2',
                                    'bg-stream-3',
                                    'bg-stream-4',
                                    'bg-stream-5',
                                    'bg-muted-foreground/25',
                                    'bg-muted-foreground/15',
                                ][pi] ?? 'bg-muted'
                            "
                            :style="{
                                width: `${((flows.links.find((l) => l.source === source.name && l.page === page.name)?.visits ?? 0) / source.visits) * 100}%`,
                            }"
                            :title="
                                t(':source to :page: :visits', {
                                    source: channelLabel(source.name),
                                    page: channelLabel(page.name),
                                    visits: plural(
                                        flows.links.find(
                                            (l) =>
                                                l.source === source.name &&
                                                l.page === page.name,
                                        )?.visits ?? 0,
                                        ':count visit',
                                        ':count visits',
                                    ),
                                })
                            "
                        >
                            <span
                                v-if="
                                    (flows.links.find(
                                        (l) =>
                                            l.source === source.name &&
                                            l.page === page.name,
                                    )?.visits ?? 0) /
                                        source.visits >
                                    0.12
                                "
                                class="absolute inset-0 truncate px-1.5 text-[11px] leading-[26px]"
                                :class="
                                    pi < 2 ? 'text-white' : 'text-foreground'
                                "
                                >{{ channelLabel(page.name) }}</span
                            >
                        </div>
                    </div>
                </li>
            </ul>
            <ul
                class="mt-5 flex flex-wrap gap-x-4 gap-y-1 border-t border-border pt-4 text-xs text-muted-foreground"
            >
                <li
                    v-for="(page, pi) in flows.nodes.pages"
                    :key="page.name"
                    class="inline-flex items-center gap-1.5"
                >
                    <span
                        class="size-2.5 rounded-sm"
                        :class="
                            [
                                'bg-river',
                                'bg-stream-2',
                                'bg-stream-3',
                                'bg-stream-4',
                                'bg-stream-5',
                                'bg-muted-foreground/25',
                                'bg-muted-foreground/15',
                            ][pi] ?? 'bg-muted'
                        "
                        aria-hidden="true"
                    />
                    {{ channelLabel(page.name) }}
                </li>
            </ul>
        </section>

        <div class="mt-4 grid gap-4 md:grid-cols-2 xl:grid-cols-3">
            <BreakdownPanel
                v-for="(tabs, panel) in panelTabs"
                :key="panel"
                :title="PANEL_TITLES[panel]"
                :site-id="site.id"
                :tabs="tabs"
                :initial="panels[panel] ?? []"
                :query="query"
                :total-visitors="summary.visitors"
                @filter="addFilter"
            />
        </div>

        <div class="mt-4">
            <EventsPanel
                :site-id="site.id"
                :events="events"
                :goals="goals"
                :query="query"
                :settings-url="`/sites/${site.id}/settings`"
                :can-manage-goals="site.canManageGoals"
                @filter="addFilter"
            />
        </div>

        <p
            v-if="dropTotal"
            class="mt-6 max-w-3xl text-sm text-muted-foreground"
        >
            {{ t('Kept out of these numbers:') }}
            <template v-for="([reason, count], i) in dropList" :key="reason">
                {{ dropLabel(reason, count)
                }}{{ i < dropList.length - 1 ? ', ' : '.' }}
            </template>
            <Link
                v-if="site.canManage"
                :href="`/sites/${site.id}/settings#exclusions`"
                class="ml-1 text-foreground underline underline-offset-4"
                >{{ t('Manage exclusions') }}</Link
            >
        </p>
    </template>
</template>
