<script setup lang="ts">
import { translatable } from '@/shared/i18n';
import { Head, useForm } from '@inertiajs/vue3';

const props = defineProps<{ timezones: string[] }>();

const browserZone = Intl.DateTimeFormat().resolvedOptions().timeZone;
const form = useForm({
    workspace: '',
    timezone: props.timezones.includes(browserZone) ? browserZone : 'UTC',
    domain: '',
    site_name: '',
});

defineOptions({
    layout: {
        title: translatable('Set up RYVR'),
        description: translatable(
            'Name your workspace and add your first site.',
        ),
    },
});
</script>

<template>
    <Head :title="t('Get started')" />
    <form class="space-y-5" @submit.prevent="form.post('/start')">
        <div>
            <label class="field-label" for="workspace">{{
                t('Workspace name')
            }}</label>
            <input
                id="workspace"
                v-model="form.workspace"
                v-focus
                class="field-input"
                :placeholder="t('Your name or company')"
                required
                maxlength="100"
            />
            <p v-if="form.errors.workspace" class="field-error">
                {{ form.errors.workspace }}
            </p>
        </div>
        <div>
            <label class="field-label" for="timezone">{{
                t('Timezone')
            }}</label>
            <select id="timezone" v-model="form.timezone" class="field-input">
                <option v-for="tz in timezones" :key="tz" :value="tz">
                    {{ tz }}
                </option>
            </select>
            <p v-if="form.errors.timezone" class="field-error">
                {{ form.errors.timezone }}
            </p>
        </div>
        <fieldset class="space-y-3 border-t border-border pt-5">
            <legend class="text-sm text-muted-foreground">
                {{ t('First site') }}
            </legend>
            <div>
                <label class="field-label" for="domain">{{
                    t('Domain')
                }}</label>
                <input
                    id="domain"
                    v-model="form.domain"
                    class="field-input"
                    placeholder="example.com"
                    required
                />
                <p v-if="form.errors.domain" class="field-error">
                    {{ form.errors.domain }}
                </p>
            </div>
            <div>
                <label class="field-label" for="site_name">{{
                    t('Site name')
                }}</label>
                <input
                    id="site_name"
                    v-model="form.site_name"
                    class="field-input"
                    :placeholder="t('Example')"
                    required
                    maxlength="100"
                />
                <p v-if="form.errors.site_name" class="field-error">
                    {{ form.errors.site_name }}
                </p>
            </div>
        </fieldset>
        <button
            type="submit"
            class="btn-primary w-full"
            :disabled="form.processing"
        >
            {{ t('Continue') }}
        </button>
    </form>
</template>
