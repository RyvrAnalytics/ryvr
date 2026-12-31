<script setup lang="ts">
import { computed, ref } from 'vue';
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from '@/shared/components/ui/dropdown-menu';
import { PERIODS } from '@/domains/reporting/useAnalyticsQuery';
import { rangeLabel } from '@/domains/reporting/format';
import { t } from '@/shared/i18n';

const props = defineProps<{ period: string; from: string; to: string }>();
const emit = defineEmits<{
    change: [period: string, from?: string, to?: string];
}>();

const QUICK = ['today', '7d', '30d', '90d', '12mo'];
const quick = PERIODS.filter((p) => QUICK.includes(p.value));
const more = PERIODS.filter((p) => !QUICK.includes(p.value));

const customOpen = ref(false);
const customFrom = ref(props.from);
const customTo = ref(props.to);

const moreLabel = computed(() => {
    if (props.period === 'custom') return rangeLabel(props.from, props.to);
    const label = more.find((p) => p.value === props.period)?.label;
    return label ? t(label) : t('More');
});

function openCustom() {
    // Inertia keeps this component mounted between period changes.
    customFrom.value = props.from;
    customTo.value = props.to;
    customOpen.value = true;
}

function choosePeriod(period: string) {
    customOpen.value = false;
    emit('change', period);
}

function applyCustom() {
    if (customFrom.value && customTo.value) {
        emit('change', 'custom', customFrom.value, customTo.value);
        customOpen.value = false;
    }
}
</script>

<template>
    <div class="flex flex-wrap items-center gap-2">
        <div
            class="inline-flex rounded-md border border-border p-0.5"
            role="radiogroup"
            :aria-label="t('Period')"
        >
            <button
                v-for="p in quick"
                :key="p.value"
                type="button"
                role="radio"
                :aria-checked="period === p.value"
                :title="t(p.label)"
                class="rounded px-2.5 py-1 text-sm transition-colors"
                :class="
                    period === p.value
                        ? 'bg-foreground text-background'
                        : 'text-muted-foreground hover:text-foreground'
                "
                @click="choosePeriod(p.value)"
            >
                {{ t(p.short) }}
            </button>
        </div>

        <DropdownMenu>
            <DropdownMenuTrigger as-child>
                <button
                    type="button"
                    class="rounded-md border border-border px-2.5 py-1 text-sm"
                    :class="
                        !QUICK.includes(period)
                            ? 'border-foreground bg-foreground text-background'
                            : 'text-muted-foreground hover:text-foreground'
                    "
                >
                    {{ moreLabel }}
                </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" class="w-48">
                <DropdownMenuItem
                    v-for="p in more"
                    :key="p.value"
                    @select="choosePeriod(p.value)"
                >
                    {{ t(p.label) }}
                </DropdownMenuItem>
                <DropdownMenuSeparator />
                <DropdownMenuItem @select="openCustom">{{
                    t('Custom range…')
                }}</DropdownMenuItem>
            </DropdownMenuContent>
        </DropdownMenu>

        <form
            v-if="customOpen"
            class="flex items-center gap-2 text-sm"
            @submit.prevent="applyCustom"
            @keydown.esc.prevent="customOpen = false"
        >
            <label class="sr-only" for="period-from">{{ t('From') }}</label>
            <input
                id="period-from"
                v-model="customFrom"
                type="date"
                class="rounded-md border border-input px-2 py-1"
                required
            />
            <span class="text-muted-foreground">{{ t('to') }}</span>
            <label class="sr-only" for="period-to">{{ t('To') }}</label>
            <input
                id="period-to"
                v-model="customTo"
                type="date"
                :min="customFrom"
                class="rounded-md border border-input px-2 py-1"
                required
            />
            <button
                type="submit"
                class="rounded-md bg-foreground px-2.5 py-1 text-background"
            >
                {{ t('Apply') }}
            </button>
            <button
                type="button"
                class="text-muted-foreground hover:text-foreground"
                @click="customOpen = false"
            >
                {{ t('Cancel') }}
            </button>
        </form>
    </div>
</template>
