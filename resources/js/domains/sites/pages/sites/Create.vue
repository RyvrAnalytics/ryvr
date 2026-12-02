<script setup lang="ts">
import { Head, Link, useForm } from '@inertiajs/vue3';
import { ref, watch } from 'vue';

const props = defineProps<{ timezone: string; timezones: string[] }>();
const form = useForm({ name: '', domain: '', timezone: props.timezone });

// The name follows the domain as it is typed, until the person writes one of their own.
const named = ref(false);
watch(
    () => form.domain,
    (domain) => {
        if (!named.value) form.name = guessName(domain);
    },
);

function guessName(domain: string): string {
    const host = domain
        .trim()
        .replace(/^https?:\/\//, '')
        .replace(/^www\./, '')
        .split('/')[0];
    const base = host?.split('.')[0] ?? '';
    return base.charAt(0).toUpperCase() + base.slice(1);
}
</script>

<template>
    <Head :title="t('Add site')" />
    <div class="max-w-md">
        <Link
            href="/sites"
            class="text-sm text-muted-foreground hover:text-foreground"
            >{{ t('Sites') }}</Link
        >
        <h1 class="mt-1 mb-6 text-3xl font-light tracking-tight">
            {{ t('Add a site') }}
        </h1>
        <form class="space-y-4" @submit.prevent="form.post('/sites')">
            <div>
                <label class="field-label" for="domain">{{
                    t('Domain')
                }}</label>
                <input
                    id="domain"
                    v-model="form.domain"
                    v-focus
                    class="field-input"
                    placeholder="example.com"
                    required
                />
                <p v-if="form.errors.domain" class="field-error">
                    {{ form.errors.domain }}
                </p>
            </div>
            <div>
                <label class="field-label" for="name">{{ t('Name') }}</label>
                <input
                    id="name"
                    v-model="form.name"
                    class="field-input"
                    :placeholder="t('Example')"
                    required
                    maxlength="100"
                    @input="named = form.name !== ''"
                />
                <p v-if="form.errors.name" class="field-error">
                    {{ form.errors.name }}
                </p>
            </div>
            <div>
                <label class="field-label" for="timezone">{{
                    t('Reporting timezone')
                }}</label>
                <select
                    id="timezone"
                    v-model="form.timezone"
                    class="field-input"
                >
                    <option v-for="tz in timezones" :key="tz" :value="tz">
                        {{ tz }}
                    </option>
                </select>
                <p class="field-help">
                    {{
                        t(
                            'Days and hours on the dashboard follow this timezone.',
                        )
                    }}
                </p>
            </div>
            <button
                type="submit"
                class="btn-primary"
                :disabled="form.processing"
            >
                {{ t('Add site') }}
            </button>
        </form>
    </div>
</template>
