<script setup lang="ts">
import { Head, Link, router } from '@inertiajs/vue3';
import { computed, ref } from 'vue';
import PeriodPicker from '@/domains/reporting/components/PeriodPicker.vue';
import SiteIcon from '@/shared/components/SiteIcon.vue';
import Sparkline from '@/domains/reporting/components/Sparkline.vue';
import StreamChart from '@/domains/reporting/components/StreamChart.vue';
import WhatChanged from '@/domains/reporting/components/WhatChanged.vue';
import type { Finding } from '@/domains/reporting/components/WhatChanged.vue';
import { PERIODS, queryParams } from '@/domains/reporting/useAnalyticsQuery';
import type { QueryState } from '@/domains/reporting/useAnalyticsQuery';
import {
    periodIncludesNow,
    useDashboardRefresh,
} from '@/domains/reporting/useDashboardRefresh';
import { plural, t } from '@/shared/i18n';
import { environmentLabel } from '@/domains/sites/environments';
import {
    change,
    formatChange,
    formatDuration,
    formatExact,
    formatNumber,
    formatPercent,
    rangeLabel,
} from '@/domains/reporting/format';

type Site = {
    id: string;
    name: string;
    domain: string;
    environment: string;
    live: number;
    visitors: number;
    visits: number;
    pageviews: number;
    bounce_rate: number;
    avg_duration: number;
    previous_visitors: number;
    sparkline: number[];
};

const props = defineProps<{
    query: QueryState;
    sites: Site[];
    canCreate: boolean;
    currents: Finding[];
    days: string[];
}>();

const perSite = computed(() =>
    props.query.interval === 'hour'
        ? t('Hourly visitors per site')
        : props.query.interval === 'month'
          ? t('Monthly visitors per site')
          : t('Daily visitors per site'),
);

type SortKey =
    | 'name'
    | 'visitors'
    | 'pageviews'
    | 'bounce_rate'
    | 'avg_duration'
    | 'change';
const sortKey = ref<SortKey>('visitors');
const sortDesc = ref(true);
const search = ref('');

const sorted = computed(() => {
    const term = search.value.trim().toLowerCase();
    const list = props.sites.filter(
        (s) =>
            !term ||
            s.name.toLowerCase().includes(term) ||
            s.domain.includes(term),
    );
    const value = (s: Site) =>
        sortKey.value === 'change'
            ? (change(s.visitors, s.previous_visitors) ?? Infinity)
            : s[sortKey.value];
    return [...list].sort((a, b) => {
        const av = value(a);
        const bv = value(b);
        const cmp =
            typeof av === 'string'
                ? av.localeCompare(bv as string)
                : (av as number) - (bv as number);
        return sortDesc.value ? -cmp : cmp;
    });
});

const totals = computed(() => {
    const sum = props.sites.reduce(
        (acc, s) => ({
            visitors: acc.visitors + s.visitors,
            previous: acc.previous + s.previous_visitors,
            pageviews: acc.pageviews + s.pageviews,
            visits: acc.visits + s.visits,
            live: acc.live + s.live,
            bounces: acc.bounces + (s.bounce_rate / 100) * s.visits,
            duration: acc.duration + s.avg_duration * s.visits,
        }),
        {
            visitors: 0,
            previous: 0,
            pageviews: 0,
            visits: 0,
            live: 0,
            bounces: 0,
            duration: 0,
        },
    );
    // Rates are recomputed from the underlying counts, never averaged across sites.
    return {
        ...sum,
        bounce_rate: sum.visits ? (sum.bounces / sum.visits) * 100 : 0,
        avg_duration: sum.visits ? sum.duration / sum.visits : 0,
    };
});

const totalDelta = computed(() =>
    change(totals.value.visitors, totals.value.previous),
);
const periodLabel = computed(() => {
    if (props.query.period === 'custom')
        return rangeLabel(props.query.from, props.query.to);
    const label = PERIODS.find((p) => p.value === props.query.period)?.label;
    return label ? t(label) : '';
});

function sortBy(key: SortKey) {
    if (sortKey.value === key) sortDesc.value = !sortDesc.value;
    else {
        sortKey.value = key;
        sortDesc.value = key !== 'name';
    }
}

function visit(changes: { period?: string; from?: string; to?: string }) {
    const params: Record<string, string> = queryParams(props.query, changes);
    router.get('/sites', params, { preserveScroll: true, preserveState: true });
}

const siteHref = (id: string) =>
    `/sites/${id}?${new URLSearchParams(queryParams(props.query, { filters: {} }))}`;
const ariaSort = (key: SortKey) =>
    sortKey.value === key
        ? sortDesc.value
            ? 'descending'
            : 'ascending'
        : 'none';
const deltaClass = (d: number | null) =>
    d === null || Math.round(d) === 0
        ? 'text-muted-foreground'
        : d > 0
          ? 'text-up'
          : 'text-down';

// The time labels and findings belong to the same moment as the numbers.
useDashboardRefresh(['query', 'sites', 'days', 'currents', 'rail'], () =>
    periodIncludesNow(props.query),
);
</script>

<template>
    <Head :title="t('All sites')" />

    <header class="mb-6 flex flex-wrap items-end justify-between gap-4">
        <h1 class="text-4xl font-light tracking-tight">{{ t('All sites') }}</h1>
        <PeriodPicker
            :period="query.period"
            :from="query.from"
            :to="query.to"
            @change="(period, from, to) => visit({ period, from, to })"
        />
    </header>

    <template v-if="sites.length">
        <div class="grid gap-4 lg:grid-cols-[minmax(0,1fr)_21rem]">
            <section class="panel" :aria-label="t('Traffic across sites')">
                <div
                    class="flex flex-wrap items-end justify-between gap-x-10 gap-y-4"
                >
                    <div>
                        <p class="text-sm text-muted-foreground">
                            {{
                                plural(
                                    sites.length,
                                    'Visitors across :count site · :period',
                                    'Visitors across :count sites · :period',
                                    { period: periodLabel },
                                )
                            }}
                        </p>
                        <p
                            class="mt-1 text-6xl leading-none font-light tracking-tight"
                            :title="formatExact(totals.visitors)"
                        >
                            {{ formatNumber(totals.visitors) }}
                        </p>
                        <p class="mt-2 text-sm" :class="deltaClass(totalDelta)">
                            {{ formatChange(totalDelta) }}
                            <span class="text-muted-foreground">{{
                                t('on the previous period')
                            }}</span>
                        </p>
                    </div>
                    <dl class="grid min-w-56 gap-0.5 text-sm">
                        <div
                            v-for="s in [
                                {
                                    label: t('Online now'),
                                    value: formatExact(totals.live),
                                },
                                {
                                    label: t('Pageviews'),
                                    value: formatNumber(totals.pageviews),
                                },
                                {
                                    label: t('Bounce rate'),
                                    value: formatPercent(totals.bounce_rate, 0),
                                },
                                {
                                    label: t('Visit duration'),
                                    value: formatDuration(
                                        Math.round(totals.avg_duration),
                                    ),
                                },
                            ]"
                            :key="s.label"
                            class="flex items-baseline gap-2"
                        >
                            <dt class="text-muted-foreground">{{ s.label }}</dt>
                            <span
                                class="min-w-3 flex-1 translate-y-[-3px] border-b border-dotted border-muted-foreground/40"
                                aria-hidden="true"
                            />
                            <dd>{{ s.value }}</dd>
                        </div>
                    </dl>
                </div>
                <div class="mt-6">
                    <StreamChart
                        :layers="
                            sites.map((s) => ({
                                name: s.name,
                                values: s.sparkline,
                            }))
                        "
                        :days="days"
                        :interval="query.interval as 'hour' | 'day' | 'month'"
                        :describe="perSite"
                    />
                </div>
            </section>

            <WhatChanged
                :findings="currents"
                :site-href="siteHref"
                :empty-text="t('Every site is tracking along as usual.')"
            />
        </div>

        <section class="panel mt-4 p-0" :aria-label="t('Sites')">
            <div class="flex flex-wrap items-center gap-4 px-5 pt-4">
                <input
                    v-if="sites.length > 6"
                    v-model="search"
                    type="search"
                    :placeholder="t('Find a site')"
                    :aria-label="t('Find a site')"
                    class="ml-auto w-48 rounded-lg border border-input bg-transparent px-2.5 py-1 text-sm"
                />
            </div>
            <div class="overflow-x-auto">
                <table class="w-full min-w-[720px] text-sm">
                    <thead class="text-left text-xs text-muted-foreground">
                        <tr>
                            <th
                                class="px-5 py-3 font-normal"
                                :aria-sort="ariaSort('name')"
                            >
                                <button
                                    type="button"
                                    class="hover:text-foreground"
                                    @click="sortBy('name')"
                                >
                                    {{ t('Site') }}
                                </button>
                            </th>
                            <th class="px-3 py-3 font-normal">
                                {{
                                    query.interval === 'hour'
                                        ? t('Hourly visitors')
                                        : query.interval === 'month'
                                          ? t('Monthly visitors')
                                          : t('Daily visitors')
                                }}
                            </th>
                            <th
                                class="px-3 py-3 text-right font-normal"
                                :aria-sort="ariaSort('visitors')"
                            >
                                <button
                                    type="button"
                                    class="hover:text-foreground"
                                    @click="sortBy('visitors')"
                                >
                                    {{ t('Visitors') }}
                                </button>
                            </th>
                            <th
                                class="px-3 py-3 text-right font-normal"
                                :aria-sort="ariaSort('change')"
                            >
                                <button
                                    type="button"
                                    class="hover:text-foreground"
                                    @click="sortBy('change')"
                                >
                                    {{ t('Change') }}
                                </button>
                            </th>
                            <th
                                class="px-3 py-3 text-right font-normal"
                                :aria-sort="ariaSort('pageviews')"
                            >
                                <button
                                    type="button"
                                    class="hover:text-foreground"
                                    @click="sortBy('pageviews')"
                                >
                                    {{ t('Pageviews') }}
                                </button>
                            </th>
                            <th
                                class="px-3 py-3 text-right font-normal"
                                :aria-sort="ariaSort('bounce_rate')"
                            >
                                <button
                                    type="button"
                                    class="hover:text-foreground"
                                    @click="sortBy('bounce_rate')"
                                >
                                    {{ t('Bounce') }}
                                </button>
                            </th>
                            <th
                                class="px-5 py-3 text-right font-normal"
                                :aria-sort="ariaSort('avg_duration')"
                            >
                                <button
                                    type="button"
                                    class="hover:text-foreground"
                                    @click="sortBy('avg_duration')"
                                >
                                    {{ t('Duration') }}
                                </button>
                            </th>
                        </tr>
                    </thead>
                    <tbody>
                        <tr
                            v-for="site in sorted"
                            :key="site.id"
                            class="group border-t border-border"
                        >
                            <td class="px-5 py-3">
                                <Link :href="siteHref(site.id)" class="block">
                                    <span class="flex items-center gap-2">
                                        <SiteIcon :domain="site.domain" />
                                        <span
                                            class="font-medium group-hover:text-river"
                                            >{{ site.name }}</span
                                        >
                                        <span
                                            v-if="
                                                site.environment !==
                                                'production'
                                            "
                                            class="text-xs text-muted-foreground"
                                            >{{
                                                environmentLabel(
                                                    site.environment,
                                                )
                                            }}</span
                                        >
                                    </span>
                                    <span
                                        class="text-xs text-muted-foreground"
                                        >{{ site.domain }}</span
                                    >
                                </Link>
                            </td>
                            <td class="px-3 py-3">
                                <Sparkline :values="site.sparkline" />
                            </td>
                            <td class="px-3 py-3 text-right text-base">
                                {{ formatNumber(site.visitors) }}
                            </td>
                            <td
                                class="px-3 py-3 text-right"
                                :class="
                                    deltaClass(
                                        change(
                                            site.visitors,
                                            site.previous_visitors,
                                        ),
                                    )
                                "
                            >
                                {{
                                    site.visitors || site.previous_visitors
                                        ? formatChange(
                                              change(
                                                  site.visitors,
                                                  site.previous_visitors,
                                              ),
                                          )
                                        : ''
                                }}
                            </td>
                            <td class="px-3 py-3 text-right">
                                {{ formatNumber(site.pageviews) }}
                            </td>
                            <td class="px-3 py-3 text-right">
                                {{
                                    site.visits
                                        ? formatPercent(site.bounce_rate, 0)
                                        : ''
                                }}
                            </td>
                            <td class="px-5 py-3 text-right">
                                {{
                                    site.visits
                                        ? formatDuration(site.avg_duration)
                                        : ''
                                }}
                            </td>
                        </tr>
                        <tr v-if="!sorted.length">
                            <td
                                colspan="7"
                                class="px-5 py-10 text-center text-muted-foreground"
                            >
                                {{ t('No sites match.') }}
                            </td>
                        </tr>
                    </tbody>
                </table>
            </div>
        </section>
        <p class="mt-3 text-xs text-muted-foreground">
            {{
                t(
                    'Visitors are counted per site, so totals are a sum of sites: one person who visits two of your sites counts twice.',
                )
            }}
        </p>
    </template>

    <section v-else class="panel max-w-lg">
        <h2 class="text-lg">{{ t('Add your first site') }}</h2>
        <p class="mt-2 text-sm text-muted-foreground">
            {{
                t(
                    'You will get one line to paste into your site. Visits show up here within a minute.',
                )
            }}
        </p>
        <Link v-if="canCreate" href="/sites/new" class="btn-primary mt-5">{{
            t('Add site')
        }}</Link>
        <p v-else class="mt-4 text-sm">
            {{ t('There are no sites yet. Ask an admin to add one.') }}
        </p>
    </section>
</template>
