<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { queryParams } from '@/domains/reporting/useAnalyticsQuery';
import type { QueryState } from '@/domains/reporting/useAnalyticsQuery';
import { formatNumber, formatPercent } from '@/domains/reporting/format';
import Trans from '@/shared/components/Trans.vue';
import { plural, t } from '@/shared/i18n';
import { useJson } from '@/shared/composables/useJson';

type EventRow = { value: string; visitors: number; events?: number };
type Goal = {
    id: string;
    name: string;
    type: string;
    value: string;
    visitors: number;
    events: number;
    rate: number;
};
type PropRow = { value: string; visitors: number; events: number };

const props = defineProps<{
    siteId: string;
    events: EventRow[];
    goals: Goal[];
    query: QueryState;
    settingsUrl: string;
    canManageGoals: boolean;
}>();
const emit = defineEmits<{ filter: [dimension: string, value: string] }>();

/** "Page /thanks, 12 visitors" under a goal's name. */
function goalLine(goal: Goal): string {
    const visitors = plural(
        goal.visitors,
        ':count visitor',
        ':count visitors',
        {
            count: formatNumber(goal.visitors),
        },
    );
    return goal.type === 'event'
        ? t('Event :value, :visitors', { value: goal.value, visitors })
        : t('Page :value, :visitors', { value: goal.value, visitors });
}

const open = ref<string | null>(null);
const keys = ref<string[]>([]);
const property = ref('');
const propRows = ref<PropRow[]>([]);
const { get, cancel, loading, failed } = useJson<{
    keys: string[];
    property: string;
    rows: PropRow[];
}>();

watch([() => props.query, () => props.events], () => {
    if (open.value) void loadProps(open.value, property.value);
});

const maxEvents = computed(() =>
    Math.max(1, ...props.events.map((e) => e.events ?? 0)),
);
const maxProps = computed(() =>
    Math.max(1, ...propRows.value.map((r) => r.events)),
);

async function loadProps(event: string, prop = '') {
    const params = new URLSearchParams({
        ...queryParams(props.query),
        event,
        property: prop,
        limit: '20',
    });
    const answer = await get(`/sites/${props.siteId}/breakdown?${params}`);
    if (!answer && !failed.value) return;
    keys.value = answer?.keys ?? [];
    property.value = answer?.property ?? '';
    propRows.value = answer?.rows ?? [];
}

function toggle(event: string) {
    if (open.value === event) {
        open.value = null;
        cancel();
        return;
    }
    open.value = event;
    keys.value = [];
    propRows.value = [];
    void loadProps(event);
}
</script>

<template>
    <section class="panel">
        <div class="grid gap-8 lg:grid-cols-[3fr_2fr]">
            <div>
                <div class="mb-3 flex items-baseline justify-between">
                    <h2 class="text-sm">{{ t('Events') }}</h2>
                    <span class="text-xs text-muted-foreground">{{
                        t('Count')
                    }}</span>
                </div>
                <ul v-if="events.length" class="space-y-0.5">
                    <li v-for="event in events" :key="event.value">
                        <div class="flex items-center gap-1">
                            <button
                                type="button"
                                class="group flex flex-1 items-baseline gap-2 py-1.5 text-left text-sm"
                                :aria-expanded="open === event.value"
                                @click="toggle(event.value)"
                            >
                                <span
                                    class="max-w-[60%] min-w-0 truncate group-hover:text-river"
                                    >{{ event.value }}</span
                                >
                                <span
                                    class="min-w-4 flex-1 translate-y-[-3px] border-b border-dotted border-muted-foreground/40"
                                    aria-hidden="true"
                                />
                                <span class="text-xs text-muted-foreground">{{
                                    plural(
                                        event.visitors,
                                        ':count visitor',
                                        ':count visitors',
                                        {
                                            count: formatNumber(event.visitors),
                                        },
                                    )
                                }}</span>
                                <span
                                    class="w-12 text-right"
                                    :style="{
                                        opacity:
                                            0.55 +
                                            0.45 *
                                                ((event.events ?? 0) /
                                                    maxEvents),
                                    }"
                                    >{{ formatNumber(event.events ?? 0) }}</span
                                >
                            </button>
                            <button
                                type="button"
                                class="rounded px-1.5 py-1 text-xs text-muted-foreground hover:text-foreground"
                                :title="
                                    t('Filter by :value', {
                                        value: event.value,
                                    })
                                "
                                @click="emit('filter', 'event', event.value)"
                            >
                                {{ t('Filter') }}
                            </button>
                        </div>

                        <div
                            v-if="open === event.value"
                            class="mb-2 ml-2 border-l border-border pt-2 pl-3"
                        >
                            <div
                                v-if="keys.length"
                                class="mb-2 flex flex-wrap gap-x-3 text-xs"
                            >
                                <span class="text-muted-foreground">{{
                                    t('Property')
                                }}</span>
                                <button
                                    v-for="key in keys"
                                    :key="key"
                                    type="button"
                                    :class="
                                        property === key
                                            ? 'text-foreground underline underline-offset-4'
                                            : 'text-muted-foreground hover:text-foreground'
                                    "
                                    @click="loadProps(event.value, key)"
                                >
                                    {{ key }}
                                </button>
                            </div>
                            <p
                                v-else-if="!loading"
                                class="pb-2 text-xs text-muted-foreground"
                            >
                                {{
                                    failed
                                        ? t('This could not be loaded.')
                                        : t('This event has no properties.')
                                }}
                            </p>
                            <ul
                                class="space-y-0.5"
                                :class="{ 'opacity-50': loading }"
                            >
                                <li
                                    v-for="row in propRows"
                                    :key="row.value"
                                    class="flex items-baseline gap-2 py-1 text-sm"
                                >
                                    <span
                                        class="max-w-[70%] min-w-0 truncate"
                                        >{{ row.value || t('(empty)') }}</span
                                    >
                                    <span
                                        class="min-w-4 flex-1 translate-y-[-3px] border-b border-dotted border-muted-foreground/40"
                                        aria-hidden="true"
                                    />
                                    <span
                                        class="w-12 text-right"
                                        :style="{
                                            opacity:
                                                0.55 +
                                                0.45 * (row.events / maxProps),
                                        }"
                                        >{{ formatNumber(row.events) }}</span
                                    >
                                </li>
                            </ul>
                        </div>
                    </li>
                </ul>
                <p v-else class="px-2 py-6 text-sm text-muted-foreground">
                    <Trans
                        :text="
                            t(
                                'No custom events yet. Send one with :call or add :attribute to a link.',
                            )
                        "
                    >
                        <template #call
                            ><code class="rounded bg-muted px-1"
                                >ryvr.track('Signup', {{ '{' }} plan: 'pro'
                                {{ '}' }})</code
                            ></template
                        >
                        <template #attribute
                            ><code class="rounded bg-muted px-1"
                                >data-ryvr-event="Signup"</code
                            ></template
                        >
                    </Trans>
                </p>
            </div>

            <div>
                <div class="mb-3 flex items-baseline justify-between">
                    <h2 class="text-sm">{{ t('Goals') }}</h2>
                    <span class="text-xs text-muted-foreground">{{
                        t('Conversion')
                    }}</span>
                </div>
                <ul v-if="goals.length" class="divide-y divide-border">
                    <li
                        v-for="goal in goals"
                        :key="goal.id"
                        class="flex items-baseline gap-3 py-2 text-sm"
                    >
                        <div class="min-w-0 flex-1">
                            <div class="truncate">{{ goal.name }}</div>
                            <div class="truncate text-xs text-muted-foreground">
                                {{ goalLine(goal) }}
                            </div>
                        </div>
                        <span class="text-lg font-light">{{
                            formatPercent(goal.rate)
                        }}</span>
                    </li>
                </ul>
                <p v-else class="py-6 text-sm text-muted-foreground">
                    {{ t('No goals yet.') }}
                    <Trans
                        v-if="canManageGoals"
                        :text="
                            t(
                                ':link to track conversion rates for a page or an event.',
                            )
                        "
                    >
                        <template #link
                            ><a
                                :href="`${settingsUrl}#goals`"
                                class="text-foreground underline underline-offset-4"
                                >{{ t('Add a goal') }}</a
                            ></template
                        >
                    </Trans>
                </p>
            </div>
        </div>
    </section>
</template>
