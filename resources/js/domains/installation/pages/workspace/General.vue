<script setup lang="ts">
import { Head, router, useForm } from '@inertiajs/vue3';
import WorkspaceNav from '@/shared/layouts/WorkspaceNav.vue';

const props = defineProps<{
    settings: { name: string; timezone: string; mcp_enabled: boolean };
    timezones: string[];
    archived: { id: string; name: string; domain: string }[];
    canManage: boolean;
    canManageSites: boolean;
}>();

const form = useForm({ ...props.settings });
</script>

<template>
    <Head :title="t('Workspace')" />
    <WorkspaceNav />

    <section class="settings-section">
        <div>
            <h2 class="font-medium">{{ t('General') }}</h2>
            <p class="mt-1 text-sm text-muted-foreground">
                {{ t('The timezone is used when sites are added together.') }}
            </p>
        </div>
        <form
            class="max-w-xl space-y-4"
            @submit.prevent="form.put('/workspace', { preserveScroll: true })"
        >
            <fieldset :disabled="!canManage" class="space-y-4">
                <div>
                    <label class="field-label" for="workspace-name">{{
                        t('Name')
                    }}</label>
                    <input
                        id="workspace-name"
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
                    <label class="field-label" for="workspace-timezone">{{
                        t('Timezone')
                    }}</label>
                    <select
                        id="workspace-timezone"
                        v-model="form.timezone"
                        class="field-input"
                    >
                        <option v-for="tz in timezones" :key="tz" :value="tz">
                            {{ tz }}
                        </option>
                    </select>
                    <p v-if="form.errors.timezone" class="field-error">
                        {{ form.errors.timezone }}
                    </p>
                </div>
                <label class="flex items-start gap-2 text-sm">
                    <input
                        v-model="form.mcp_enabled"
                        type="checkbox"
                        class="mt-0.5"
                    />
                    <span
                        >{{
                            t('Allow AI assistants to read analytics over MCP')
                        }}
                        <span class="block text-xs text-muted-foreground">{{
                            t(
                                'Members still need a key, and assistants only see the sites that key allows.',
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

    <section v-if="archived.length" class="settings-section">
        <div>
            <h2 class="font-medium">{{ t('Archived sites') }}</h2>
            <p class="mt-1 text-sm text-muted-foreground">
                {{ t('These sites stopped collecting. Their data is kept.') }}
            </p>
        </div>
        <ul
            class="max-w-xl divide-y divide-border rounded-lg border border-border"
        >
            <li
                v-for="site in archived"
                :key="site.id"
                class="flex items-center gap-3 px-3 py-2.5 text-sm"
            >
                <span class="flex-1"
                    >{{ site.name }}
                    <span class="text-muted-foreground">{{
                        site.domain
                    }}</span></span
                >
                <button
                    v-if="canManageSites"
                    type="button"
                    class="text-muted-foreground hover:text-foreground"
                    @click="
                        router.post(
                            `/workspace/sites/${site.id}/restore`,
                            {},
                            { preserveScroll: true },
                        )
                    "
                >
                    {{ t('Restore') }}
                </button>
            </li>
        </ul>
    </section>
</template>
