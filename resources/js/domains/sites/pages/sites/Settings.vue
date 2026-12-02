<script setup lang="ts">
import { Head, Link, router, useForm, usePage } from '@inertiajs/vue3';
import { computed, ref } from 'vue';
import BuiltInFilters from '@/domains/exclusions/components/BuiltInFilters.vue';
import ExclusionRules from '@/domains/exclusions/components/ExclusionRules.vue';
import Trans from '@/shared/components/Trans.vue';
import type { Rule } from '@/domains/exclusions/components/ExclusionRules.vue';

const HEAD = '<head>';

type FieldOption = {
    value: string;
    label: string;
    operators: { value: string; label: string }[];
};

const props = defineProps<{
    site: {
        id: string;
        name: string;
        domain: string;
        allowed_hostnames: string[];
        timezone: string;
        environment: string;
        hash_routing: boolean;
        ingest_key: string | null;
    };
    scriptUrl: string;
    timezones: string[];
    rules: Rule[];
    orgRules: Rule[];
    goals: { id: string; name: string; type: string; value: string }[];
    fields: FieldOption[];
    canManage: boolean;
    canManageGoals: boolean;
    canManageExclusions: boolean;
    clientIp: string;
    secretKeys: { id: string; preview: string }[];
}>();

const page = usePage();
const newIngestKey = computed(() => page.props.once?.newIngestKey);
const secretAction = useForm({});
async function copySecret() {
    if (newIngestKey.value)
        await navigator.clipboard.writeText(newIngestKey.value);
}

const form = useForm({
    name: props.site.name,
    domain: props.site.domain,
    allowed_hostnames: props.site.allowed_hostnames.join('\n'),
    timezone: props.site.timezone,
    environment: props.site.environment,
    hash_routing: props.site.hash_routing,
});

function save() {
    form.transform((data) => ({
        ...data,
        allowed_hostnames: data.allowed_hostnames
            .split(/[\s,]+/)
            .map((h) => h.trim())
            .filter(Boolean),
    })).put(`/sites/${props.site.id}/settings`, { preserveScroll: true });
}

const snippet = computed(() => {
    const attrs = [
        `defer`,
        `src="${props.scriptUrl}"`,
        `data-key="${props.site.ingest_key}"`,
    ];
    if (props.site.hash_routing) attrs.push('data-hash');
    return `<script ${attrs.join(' ')}></` + `script>`;
});
const copied = ref(false);
async function copySnippet() {
    await navigator.clipboard.writeText(snippet.value);
    copied.value = true;
    setTimeout(() => (copied.value = false), 2000);
}

const goal = useForm({ name: '', type: 'pageview', value: '' });
function addGoal() {
    goal.post(`/sites/${props.site.id}/goals`, {
        preserveScroll: true,
        onSuccess: () => goal.reset(),
    });
}

const confirmRotate = ref(false);
const deleteForm = useForm({ confirm: '' });
const showDelete = ref(false);
</script>

<template>
    <Head :title="t(':site settings', { site: site.name })" />

    <div class="mb-6">
        <Link
            :href="`/sites/${site.id}`"
            class="text-sm text-muted-foreground hover:text-foreground"
            >{{ site.name }}</Link
        >
        <h1 class="mt-1 text-3xl font-light tracking-tight">
            {{ t('Settings') }}
        </h1>
    </div>

    <section
        v-if="site.ingest_key"
        class="settings-section"
        aria-labelledby="tracking"
    >
        <div>
            <h2 id="tracking" class="font-medium">{{ t('Tracking code') }}</h2>
            <p class="mt-1 text-sm text-muted-foreground">
                {{
                    t(
                        'Paste this into the :head of every page. No cookies, no consent banner needed for basic counting.',
                        { head: HEAD },
                    )
                }}
            </p>
        </div>
        <div class="min-w-0">
            <div
                class="relative rounded-lg border border-border bg-surface p-4 pr-20 text-[13px]"
            >
                <code class="block break-all">{{ snippet }}</code>
                <button
                    type="button"
                    class="absolute top-3 right-3 rounded border border-border bg-background px-2 py-0.5 text-xs hover:bg-muted"
                    @click="copySnippet"
                >
                    {{ copied ? t('Copied') : t('Copy') }}
                </button>
            </div>
            <details class="mt-3 text-sm">
                <summary
                    class="cursor-pointer text-muted-foreground hover:text-foreground"
                >
                    {{ t('Custom events, revenue and consent') }}
                </summary>
                <div class="mt-3 space-y-3 text-muted-foreground">
                    <p>
                        {{ t('Track an action:') }}
                        <code class="rounded bg-muted px-1 text-foreground"
                            >ryvr.track('Signup', { plan: 'pro' })</code
                        >
                    </p>
                    <p>
                        {{ t('With revenue:') }}
                        <code class="rounded bg-muted px-1 text-foreground"
                            >ryvr.track('Purchase', { sku: 'A1' }, { revenue:
                            49, currency: 'CAD' })</code
                        >
                    </p>
                    <p>
                        <Trans
                            :text="
                                t('Without JavaScript: add :code to a link.')
                            "
                        >
                            <template #code
                                ><code
                                    class="rounded bg-muted px-1 text-foreground"
                                    >data-ryvr-event="Download brochure"</code
                                ></template
                            >
                        </Trans>
                    </p>
                    <p>
                        <Trans
                            :text="
                                t(
                                    'Outbound links and file downloads are tracked automatically. Turn that off with :code.',
                                )
                            "
                        >
                            <template #code
                                ><code
                                    class="rounded bg-muted px-1 text-foreground"
                                    >data-auto-links="false"</code
                                ></template
                            >
                        </Trans>
                    </p>
                    <p>
                        <Trans
                            :text="
                                t(
                                    'To wait for consent, add :attribute and call :call once the visitor agrees.',
                                )
                            "
                        >
                            <template #attribute
                                ><code
                                    class="rounded bg-muted px-1 text-foreground"
                                    >data-consent="required"</code
                                ></template
                            >
                            <template #call
                                ><code
                                    class="rounded bg-muted px-1 text-foreground"
                                    >ryvr.consent(true)</code
                                ></template
                            >
                        </Trans>
                    </p>
                </div>
            </details>
            <div v-if="canManage" class="mt-4 flex items-center gap-3 text-sm">
                <template v-if="!confirmRotate">
                    <button
                        type="button"
                        class="text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
                        @click="confirmRotate = true"
                    >
                        {{ t('Create a new key') }}
                    </button>
                </template>
                <template v-else>
                    <span>{{
                        t('The current key stops working immediately.')
                    }}</span>
                    <button
                        type="button"
                        class="btn-danger"
                        @click="
                            router.post(
                                `/sites/${site.id}/rotate-key`,
                                {},
                                {
                                    preserveScroll: true,
                                    onFinish: () => (confirmRotate = false),
                                },
                            )
                        "
                    >
                        {{ t('Replace key') }}
                    </button>
                    <button
                        type="button"
                        class="text-muted-foreground"
                        @click="confirmRotate = false"
                    >
                        {{ t('Cancel') }}
                    </button>
                </template>
            </div>
        </div>
    </section>

    <section
        v-if="canManage"
        class="settings-section"
        aria-labelledby="secret-ingest"
    >
        <div>
            <h2 id="secret-ingest" class="font-medium">
                {{ t('Server ingestion') }}
            </h2>
            <p class="mt-1 text-sm text-muted-foreground">
                {{
                    t(
                        'Send events to /v1/batch with a secret key. Keep it on your server.',
                    )
                }}
            </p>
        </div>
        <div class="min-w-0 space-y-4">
            <div
                v-if="newIngestKey"
                class="rounded-lg border border-river p-4 text-sm"
            >
                <p class="mb-2 font-medium">
                    {{ t('Copy this key now. It is shown only once.') }}
                </p>
                <div class="flex gap-2">
                    <input
                        :value="newIngestKey"
                        readonly
                        class="field-input"
                        :aria-label="t('New secret ingest key')"
                        @focus="($event.target as HTMLInputElement).select()"
                    />
                    <button
                        type="button"
                        class="btn-primary shrink-0"
                        @click="copySecret"
                    >
                        {{ t('Copy') }}
                    </button>
                </div>
            </div>
            <ul
                v-if="secretKeys.length"
                class="divide-y divide-border rounded-lg border border-border"
            >
                <li
                    v-for="key in secretKeys"
                    :key="key.id"
                    class="flex flex-wrap items-center gap-3 px-3 py-2.5 text-sm"
                >
                    <code class="flex-1">{{ key.preview }}</code>
                    <button
                        type="button"
                        class="text-muted-foreground hover:underline"
                        :disabled="secretAction.processing"
                        @click="
                            secretAction.post(
                                `/sites/${site.id}/secret-keys/${key.id}/rotate`,
                                { preserveScroll: true },
                            )
                        "
                    >
                        {{ t('Rotate') }}
                    </button>
                    <button
                        type="button"
                        class="text-destructive hover:underline"
                        :disabled="secretAction.processing"
                        @click="
                            secretAction.delete(
                                `/sites/${site.id}/secret-keys/${key.id}`,
                                { preserveScroll: true },
                            )
                        "
                    >
                        {{ t('Revoke') }}
                    </button>
                </li>
            </ul>
            <p v-else class="text-sm text-muted-foreground">
                {{ t('No secret ingest keys.') }}
            </p>
            <button
                type="button"
                class="btn-primary"
                :disabled="secretAction.processing"
                @click="
                    secretAction.post(`/sites/${site.id}/secret-keys`, {
                        preserveScroll: true,
                    })
                "
            >
                {{ t('Create secret key') }}
            </button>
            <p class="text-xs text-muted-foreground">
                {{ t('Rotating or revoking a key stops it immediately.') }}
            </p>
        </div>
    </section>

    <section class="settings-section" aria-labelledby="general">
        <div>
            <h2 id="general" class="font-medium">{{ t('Site') }}</h2>
            <p class="mt-1 text-sm text-muted-foreground">
                {{ t('Hits from hostnames not listed here are dropped.') }}
            </p>
        </div>
        <form class="max-w-xl space-y-4" @submit.prevent="save">
            <fieldset :disabled="!canManage" class="space-y-4">
                <div>
                    <label class="field-label" for="name">{{
                        t('Name')
                    }}</label>
                    <input
                        id="name"
                        v-model="form.name"
                        class="field-input"
                        required
                        maxlength="100"
                    />
                    <p v-if="form.errors.name" class="field-error">
                        {{ form.errors.name }}
                    </p>
                </div>
                <div>
                    <label class="field-label" for="domain">{{
                        t('Domain')
                    }}</label>
                    <input
                        id="domain"
                        v-model="form.domain"
                        class="field-input"
                        required
                        placeholder="example.com"
                    />
                    <p class="field-help">
                        {{ t('The www. version is included automatically.') }}
                    </p>
                    <p v-if="form.errors.domain" class="field-error">
                        {{ form.errors.domain }}
                    </p>
                </div>
                <div>
                    <label class="field-label" for="hosts">{{
                        t('Other hostnames')
                    }}</label>
                    <textarea
                        id="hosts"
                        v-model="form.allowed_hostnames"
                        rows="3"
                        class="field-input"
                        placeholder="app.example.com
*.example.dev"
                    />
                    <p class="field-help">
                        {{
                            t(
                                'One per line. Use *.example.com for every subdomain.',
                            )
                        }}
                    </p>
                    <p v-if="form.errors.allowed_hostnames" class="field-error">
                        {{ form.errors.allowed_hostnames }}
                    </p>
                </div>
                <div class="grid gap-4 sm:grid-cols-2">
                    <div>
                        <label class="field-label" for="timezone">{{
                            t('Reporting timezone')
                        }}</label>
                        <select
                            id="timezone"
                            v-model="form.timezone"
                            class="field-input"
                        >
                            <option
                                v-for="tz in timezones"
                                :key="tz"
                                :value="tz"
                            >
                                {{ tz }}
                            </option>
                        </select>
                    </div>
                    <div>
                        <label class="field-label" for="environment">{{
                            t('Environment')
                        }}</label>
                        <select
                            id="environment"
                            v-model="form.environment"
                            class="field-input"
                        >
                            <option value="production">
                                {{ t('Production') }}
                            </option>
                            <option value="staging">{{ t('Staging') }}</option>
                            <option value="development">
                                {{ t('Development') }}
                            </option>
                        </select>
                    </div>
                </div>
                <label class="flex items-start gap-2 text-sm">
                    <input
                        v-model="form.hash_routing"
                        type="checkbox"
                        class="mt-0.5"
                    />
                    <span
                        >{{ t('Count #/routes as separate pages') }}
                        <span class="block text-xs text-muted-foreground">{{
                            t(
                                'For single-page apps that use hash-based routing.',
                            )
                        }}</span></span
                    >
                </label>
                <button
                    v-if="canManage"
                    type="submit"
                    class="btn-primary"
                    :disabled="form.processing"
                >
                    {{ t('Save changes') }}
                </button>
            </fieldset>
        </form>
    </section>

    <section id="goals" class="settings-section" aria-labelledby="goals-title">
        <div>
            <h2 id="goals-title" class="font-medium">{{ t('Goals') }}</h2>
            <p class="mt-1 text-sm text-muted-foreground">
                {{
                    t(
                        'A goal counts the visitors who reached a page or triggered an event, and shows the conversion rate.',
                    )
                }}
            </p>
        </div>
        <div class="max-w-xl">
            <ul
                v-if="goals.length"
                class="mb-5 divide-y divide-border rounded-lg border border-border"
            >
                <li
                    v-for="g in goals"
                    :key="g.id"
                    class="flex items-center gap-3 px-3 py-2.5 text-sm"
                >
                    <span class="flex-1">{{ g.name }}</span>
                    <span class="text-muted-foreground">{{
                        g.type === 'event' ? t('Event') : t('Page')
                    }}</span>
                    <code class="rounded bg-muted px-1.5 text-[13px]">{{
                        g.value
                    }}</code>
                    <button
                        v-if="canManageGoals"
                        type="button"
                        class="text-destructive hover:underline"
                        @click="
                            router.delete(`/sites/${site.id}/goals/${g.id}`, {
                                preserveScroll: true,
                            })
                        "
                    >
                        {{ t('Remove') }}
                    </button>
                </li>
            </ul>
            <form
                v-if="canManageGoals"
                class="grid gap-3 sm:grid-cols-[1fr_8rem_1fr_auto] sm:items-end"
                @submit.prevent="addGoal"
            >
                <div>
                    <label class="field-label" for="goal-name">{{
                        t('Name')
                    }}</label>
                    <input
                        id="goal-name"
                        v-model="goal.name"
                        class="field-input"
                        required
                        :placeholder="t('Signed up')"
                    />
                </div>
                <div>
                    <label class="field-label" for="goal-type">{{
                        t('Type')
                    }}</label>
                    <select
                        id="goal-type"
                        v-model="goal.type"
                        class="field-input"
                    >
                        <option value="pageview">{{ t('Page') }}</option>
                        <option value="event">{{ t('Event') }}</option>
                    </select>
                </div>
                <div>
                    <label class="field-label" for="goal-value">{{
                        goal.type === 'event' ? t('Event name') : t('Page path')
                    }}</label>
                    <input
                        id="goal-value"
                        v-model="goal.value"
                        class="field-input"
                        required
                        :placeholder="
                            goal.type === 'event'
                                ? 'Signup'
                                : t(':example or :pattern', {
                                      example: '/thanks',
                                      pattern: '/blog/*',
                                  })
                        "
                    />
                </div>
                <button
                    type="submit"
                    class="btn-primary"
                    :disabled="goal.processing"
                >
                    {{ t('Add goal') }}
                </button>
                <p
                    v-if="goal.errors.value || goal.errors.name"
                    class="field-error sm:col-span-4"
                >
                    {{ goal.errors.value || goal.errors.name }}
                </p>
            </form>
        </div>
    </section>

    <section
        id="exclusions"
        class="settings-section"
        aria-labelledby="exclusions-title"
    >
        <div>
            <h2 id="exclusions-title" class="font-medium">
                {{ t('Exclusions') }}
            </h2>
            <p class="mt-1 text-sm text-muted-foreground">
                {{
                    t(
                        'Traffic that matches a rule is not counted for this site. Rules apply to new hits only.',
                    )
                }}
            </p>
        </div>
        <div class="max-w-2xl space-y-8">
            <ExclusionRules
                :rules="rules"
                :fields="fields"
                :base-url="`/sites/${site.id}/exclusions`"
                :can-manage="canManageExclusions"
                :client-ip="clientIp"
            />
            <div v-if="orgRules.length" class="text-sm">
                <p class="mb-2 text-muted-foreground">
                    {{ t('Also applied to every site:') }}
                </p>
                <ul class="space-y-1">
                    <li
                        v-for="rule in orgRules"
                        :key="rule.id"
                        :class="{ 'opacity-50': !rule.enabled }"
                    >
                        {{ rule.field_label }} {{ rule.operator_label }}
                        <code class="rounded bg-muted px-1">{{
                            rule.value
                        }}</code>
                    </li>
                </ul>
                <Link
                    href="/workspace/exclusions"
                    class="mt-2 inline-block text-muted-foreground underline underline-offset-4 hover:text-foreground"
                    >{{ t('Edit these rules') }}</Link
                >
            </div>
            <BuiltInFilters />
        </div>
    </section>

    <section v-if="canManage" class="settings-section" aria-labelledby="danger">
        <div>
            <h2 id="danger" class="font-medium">
                {{ t('Archive or delete') }}
            </h2>
        </div>
        <div class="max-w-xl space-y-6 text-sm">
            <div class="flex flex-wrap items-center justify-between gap-3">
                <p class="text-muted-foreground">
                    {{
                        t(
                            'Archiving stops tracking and hides the site. Data is kept and you can restore it later.',
                        )
                    }}
                </p>
                <button
                    type="button"
                    class="btn-secondary"
                    @click="router.post(`/sites/${site.id}/archive`)"
                >
                    {{ t('Archive site') }}
                </button>
            </div>
            <div>
                <div class="flex flex-wrap items-center justify-between gap-3">
                    <p class="text-muted-foreground">
                        {{
                            t(
                                'Deleting removes the site and every event recorded for it. This cannot be undone.',
                            )
                        }}
                    </p>
                    <button
                        v-if="!showDelete"
                        type="button"
                        class="btn-danger"
                        @click="showDelete = true"
                    >
                        {{ t('Delete site') }}
                    </button>
                </div>
                <form
                    v-if="showDelete"
                    class="mt-3 flex flex-wrap items-end gap-3"
                    @submit.prevent="deleteForm.delete(`/sites/${site.id}`)"
                >
                    <div class="flex-1">
                        <label class="field-label" for="confirm-delete"
                            ><Trans :text="t('Type :domain to confirm')"
                                ><template #domain
                                    ><strong>{{
                                        site.domain
                                    }}</strong></template
                                ></Trans
                            ></label
                        >
                        <input
                            id="confirm-delete"
                            v-model="deleteForm.confirm"
                            class="field-input"
                            autocomplete="off"
                        />
                        <p v-if="deleteForm.errors.confirm" class="field-error">
                            {{ deleteForm.errors.confirm }}
                        </p>
                    </div>
                    <button
                        type="submit"
                        class="btn-danger"
                        :disabled="
                            deleteForm.confirm !== site.domain ||
                            deleteForm.processing
                        "
                    >
                        {{ t('Delete permanently') }}
                    </button>
                </form>
            </div>
        </div>
    </section>
</template>
